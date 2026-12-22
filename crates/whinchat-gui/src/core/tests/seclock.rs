//! The lock and the panic lock against calls that are busy: nothing leaves this device after the
//! lock returned, also while the call actor still waits for a slow backend, and no device opens
//! for a call of before the lock, even when the person unlocked meanwhile. Synthetic devices and media, a recording socket: nothing real is opened or sent.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use whinchat_media::proto::{Event as MediaEvent, NetTransport, SessionId, SocketId};
use whinchat_plugin_net::Egress;
use whinchat_protocol::{CallKind, CallState};
use whinchat_tls::netconf::{NetConf, ProxyMode};

use super::devices::{KEY, accept, cmd, ring, slow, state_of};
use super::*;
use crate::core::calls::{CallsConfig, MediaMode};
use crate::core::devices::synthetic::SyntheticDevices;
use crate::core::devices::{DevicesConfig, Slot};
use crate::core::hub::calls_net::NetSetup;
use crate::core::hub::calls_net::io::{BoxFut, Datagram, Dialer, Stream};
use crate::core::{CallCommand, Password, PrivacyCommand};

/// Datagram sockets that only write down when they sent; they reach no network.
#[derive(Debug, Default)]
struct Recorder {
    sent: Mutex<Vec<Instant>>,
}

struct RecUdp(Arc<Recorder>);

impl Datagram for RecUdp {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(SocketAddr::from(([192, 0, 2, 1], 40_000)))
    }
    fn send_to<'a>(&'a self, data: &'a [u8], _to: SocketAddr) -> BoxFut<'a, io::Result<usize>> {
        self.0.sent.lock().unwrap().push(Instant::now());
        Box::pin(async move { Ok(data.len()) })
    }
    fn recv_from<'a>(&'a self, _: &'a mut [u8]) -> BoxFut<'a, io::Result<(usize, SocketAddr)>> {
        Box::pin(std::future::pending())
    }
}

#[derive(Debug)]
struct RecDialer(Arc<Recorder>);

impl Dialer for RecDialer {
    fn resolve<'a>(&'a self, _: &'a str) -> BoxFut<'a, io::Result<Vec<IpAddr>>> {
        Box::pin(async { Err(io::ErrorKind::NotFound.into()) })
    }
    fn udp_socket(&self, _: IpAddr) -> BoxFut<'_, io::Result<Arc<dyn Datagram>>> {
        let r = self.0.clone();
        Box::pin(async move { Ok(Arc::new(RecUdp(r)) as Arc<dyn Datagram>) })
    }
    fn tcp(&self, _: SocketAddr) -> BoxFut<'_, io::Result<Box<dyn Stream>>> {
        Box::pin(async { Err(io::ErrorKind::Unsupported.into()) })
    }
    fn tls<'a>(
        &'a self,
        _: &'a str,
        _: Box<dyn Stream>,
    ) -> BoxFut<'a, io::Result<Box<dyn Stream>>> {
        Box::pin(async { Err(io::ErrorKind::Unsupported.into()) })
    }
}

async fn up(name: &str) -> (Harness, Arc<Fake>, Arc<SyntheticDevices>, Arc<Recorder>) {
    let factory = FakeFactory::new(&["p1"]);
    let devices = Arc::new(SyntheticDevices::new());
    let rec = Arc::new(Recorder::default());
    let (d, r) = (devices.clone(), rec.clone());
    let h = start_with(name, &factory, move |c, _| {
        c.calls = CallsConfig {
            media: MediaMode::Synthetic,
            timeouts: slow(),
            devices: DevicesConfig { factory: d },
            net: NetSetup {
                dialer: Some(Arc::new(RecDialer(r))),
                egress: Some(Egress::new(
                    NetConf {
                        proxy: ProxyMode::Direct,
                        ..NetConf::default()
                    },
                    None,
                    Vec::new(),
                )),
                gather: false,
                // The peer of `ring` has a documentation address.
                permissive: true,
            },
            net_watch: None,
        };
    });
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    (h, f, devices, rec)
}

/// The address of the candidate that `ring` gives the call.
fn peer() -> SocketAddr {
    SocketAddr::from(([192, 0, 2, 77], 51_000))
}

fn net_send(h: &Harness) {
    h.core.calls_inject_media(MediaEvent::NetSend {
        session: SessionId(1),
        socket: SocketId(1),
        to: Some(peer()),
        data: b"rtp".to_vec(),
    });
}

fn unlock(h: &Harness) {
    h.send(Command::Privacy(PrivacyCommand::Unlock(Password(
        String::new(),
    ))));
}

/// The person unlocks before the actor, busy with a slow backend, got to end the calls: the call
/// of before the lock does not get its microphone back, and the datagrams the media process asked
/// for before the lock do not leave after it.
// Several threads, as in the program: a socket task can send while the actor goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_of_before_the_lock_sends_nothing_and_gets_no_device_after_an_early_unlock() {
    let (h, f, d, rec) = up("seclock-net").await;
    let p = d.probe();
    ring(&h, &f, "in-1", CallKind::Audio).await;
    accept(&h, "in-1", CallKind::Audio);
    until_ok("active", || state_of(&h) == Some(CallState::Active)).await;
    h.core.calls_inject_media(MediaEvent::NetOpen {
        session: SessionId(1),
        socket: SocketId(1),
        transport: NetTransport::Udp,
        target: None,
    });
    // The socket works: a datagram goes to the peer.
    net_send(&h);
    until_ok("one datagram", || rec.sent.lock().unwrap().len() == 1).await;
    // The actor waits for a server that does not answer a new call ...
    let start = Fake::hold(&f.start_gate);
    cmd(
        &h,
        CallCommand::Start {
            account: KEY.into(),
            conversation: "c2".into(),
            kind: CallKind::Audio,
        },
    );
    until_ok("the actor waits", || {
        f.calls().iter().any(|c| c.starts_with("start_call c2"))
    })
    .await;
    // ... while the media process asks for more datagrams.
    net_send(&h);
    net_send(&h);
    let locked = Instant::now();
    h.core.panic_lock();
    unlock(&h);
    until_ok("unlocked", || !h.core.is_locked()).await;
    drop(start);
    until_ok("all ended", || h.core.calls_view().calls.is_empty()).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let after: Vec<Instant> = rec
        .sent
        .lock()
        .unwrap()
        .iter()
        .copied()
        .filter(|t| *t >= locked)
        .collect();
    assert!(
        after.is_empty(),
        "{} datagrams left after the lock",
        after.len()
    );
    assert_eq!(
        p.opened_total(Slot::Microphone),
        1,
        "the microphone opened again"
    );
}

/// The answer to "accept" comes after the lock, and the person unlocked meanwhile: the call
/// does not come back to life, no microphone and no camera open for it.
#[tokio::test]
async fn an_answer_accepted_while_the_lock_came_opens_no_device_after_an_unlock() {
    let (h, f, d, _) = up("seclock-accept").await;
    let p = d.probe();
    ring(&h, &f, "in-1", CallKind::Video).await;
    let gate = Fake::hold(&f.accept_gate);
    accept(&h, "in-1", CallKind::Video);
    until_ok("the actor waits", || {
        f.calls().iter().any(|c| c.starts_with("accept_call in-1"))
    })
    .await;
    h.core.panic_lock();
    unlock(&h);
    until_ok("unlocked", || !h.core.is_locked()).await;
    drop(gate);
    until_ok("ended", || h.core.calls_view().calls.is_empty()).await;
    assert_eq!(p.opened_total(Slot::Microphone), 0, "the microphone opened");
    assert_eq!(p.opened_total(Slot::Camera), 0, "the camera opened");
    assert!(
        f.calls().iter().any(|c| c == "hangup in-1"),
        "the other side is told: {:?}",
        f.calls()
    );
}
