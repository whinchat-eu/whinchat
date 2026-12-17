//! The request loop of the plugin process, generic over its two streams so that the tests
//! can run it without a sandbox. The program (`main.rs`) puts the sandbox on first.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use url::Url;
use whinchat_ipc::plugin::{
    CallOutput, FromHost, LoadSpec, MAX_MODULE_BYTES, ToHost, read_to_host, write_from_host,
};
use whinchat_plugins::host::{HttpError, HttpProvider};
use whinchat_plugins::manifest::{Manifest, Permission};
use whinchat_sandbox::SandboxReport;

use crate::runtime::{CallContext, Limits, Plugin, Runtime};

/// Why the loop ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Exit {
    /// The interface closed the pipe between two frames.
    Closed,
    /// A frame that must not come (the interface never sends it; a bug or an attack).
    Protocol(String),
    /// The pipe broke.
    Io(String),
}

struct Channel<R, W> {
    input: Mutex<R>,
    output: Mutex<W>,
    /// The call whose `http_get` is being answered.
    call: AtomicU64,
    /// A frame came that did not belong: the loop ends after the call.
    broken: AtomicBool,
}

/// `http_get` of the plugin, forwarded to the interface (the broker) over the pipe.
struct Broker<R, W>(Arc<Channel<R, W>>);

impl<R: Read + Send, W: Write + Send> HttpProvider for Broker<R, W> {
    fn get(&self, url: &Url, max_bytes: usize) -> Result<Vec<u8>, HttpError> {
        let ch = &self.0;
        let id = ch.call.load(Ordering::Relaxed);
        let fail = |why: &str| HttpError::Failed(why.into());
        let mut out = ch.output.lock().map_err(|_| fail("poisoned"))?;
        write_from_host(
            &mut *out,
            &FromHost::HttpGet {
                id,
                url: url.as_str().as_bytes().to_vec(),
                max_bytes: u32::try_from(max_bytes).unwrap_or(u32::MAX),
            },
        )
        .map_err(|_| {
            ch.broken.store(true, Ordering::Relaxed);
            fail("pipe")
        })?;
        drop(out);
        let mut input = ch.input.lock().map_err(|_| fail("poisoned"))?;
        match read_to_host(&mut *input) {
            Ok(Some(ToHost::HttpReply { id: got, result })) if got == id => {
                result.map_err(|code| HttpError::Failed(format!("refused: {code}")))
            }
            _ => {
                ch.broken.store(true, Ordering::Relaxed);
                Err(fail("protocol"))
            }
        }
    }
}

fn manifest_of(spec: &LoadSpec) -> Result<Manifest, String> {
    let perms: Option<BTreeSet<Permission>> = spec
        .permissions
        .iter()
        .map(|p| Permission::parse(p))
        .collect();
    Ok(Manifest {
        name: spec.name.clone(),
        version: spec.version.clone(),
        description: String::new(),
        module: String::new(),
        sha256: spec.sha256,
        permissions: perms.ok_or("unknown permission")?,
        hosts: spec.hosts.clone(),
    })
}

/// Runs the loop: `Ready`, one `Load`, then calls until the pipe closes.
pub fn serve<R, W>(input: R, output: W, report: SandboxReport, limits: Limits) -> Exit
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    let ch = Arc::new(Channel {
        input: Mutex::new(input),
        output: Mutex::new(output),
        call: AtomicU64::new(0),
        broken: AtomicBool::new(false),
    });
    let send = |m: &FromHost| -> Result<(), Exit> {
        let mut out = ch.output.lock().map_err(|_| Exit::Io("poisoned".into()))?;
        write_from_host(&mut *out, m).map_err(|e| Exit::Io(e.to_string()))
    };
    let recv = || -> Result<Option<ToHost>, Exit> {
        let mut input = ch.input.lock().map_err(|_| Exit::Io("poisoned".into()))?;
        read_to_host(&mut *input).map_err(|e| Exit::Protocol(e.to_string()))
    };
    let run = || -> Result<(), Exit> {
        send(&FromHost::Ready(report))?;
        let spec = match recv()? {
            Some(ToHost::Load(spec)) => spec,
            None => return Err(Exit::Closed),
            Some(_) => return Err(Exit::Protocol("first frame is not Load".into())),
        };
        // Everything about the module is checked again here: this process trusts nothing.
        let loaded = (|| {
            if spec.module.len() > MAX_MODULE_BYTES {
                return Err("module too large".to_string());
            }
            if whinchat_plugins::registry::sha256_bytes(&spec.module) != spec.sha256 {
                return Err("module does not match its hash".to_string());
            }
            let manifest = manifest_of(&spec)?;
            // The engine, its timer thread and the compile: all inside the sandbox.
            let rt = Runtime::new(limits).map_err(|e| e.to_string())?;
            let plugin = rt
                .load_bytes(manifest, &spec.module)
                .map_err(|e| e.to_string())?;
            Ok((rt, plugin))
        })();
        let (rt, plugin): (Runtime, Plugin) = match loaded {
            Ok(v) => {
                send(&FromHost::Loaded)?;
                v
            }
            Err(why) => {
                send(&FromHost::LoadFailed(why))?;
                return Err(Exit::Closed);
            }
        };
        drop(spec);
        let http: Arc<dyn HttpProvider> = Arc::new(Broker(ch.clone()));
        loop {
            let (id, request, granted) = match recv()? {
                Some(ToHost::Call {
                    id,
                    request,
                    granted,
                }) => (id, request, granted),
                None => return Err(Exit::Closed),
                Some(_) => return Err(Exit::Protocol("unexpected frame".into())),
            };
            ch.call.store(id, Ordering::Relaxed);
            let ctx = CallContext {
                granted: granted
                    .iter()
                    .filter_map(|p| Permission::parse(p))
                    .collect(),
                http: http.clone(),
            };
            let result = plugin
                .call(&rt, &request, &ctx)
                .map(|o| CallOutput {
                    response: o.response,
                    log: o.log,
                    fuel_used: o.fuel_used,
                })
                .map_err(|e| e.to_string());
            if ch.broken.load(Ordering::Relaxed) {
                return Err(Exit::Protocol("broken during a call".into()));
            }
            send(&FromHost::Done { id, result })?;
        }
    };
    match run() {
        Err(e) => e,
        Ok(()) => Exit::Closed,
    }
}
