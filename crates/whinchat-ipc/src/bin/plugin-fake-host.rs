//! A hostile plugin process for the tests of `whinchat_ipc::plugin`: speaks the protocol,
//! then misbehaves as `PLUGIN_FAKE_MODE` says. Not installed or packaged.
//!
//! `flood`: asks for 6 URLs in one call. `wrong-id`: answers for another call. `big-url`:
//! asks for an over-long URL. `big-answer`: answers with a body above the frame limit.
//! `garbage`: writes junk after `Loaded`. `huge-body`: asks for more than the plugin may take.

#[cfg(unix)]
fn main() {
    use std::io::Write;

    use whinchat_ipc::plugin::{CallOutput, FromHost, ToHost, read_to_host, write_from_host};

    let mode = std::env::var("PLUGIN_FAKE_MODE").unwrap_or_default();
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    let report = whinchat_sandbox::SandboxReport::default();
    write_from_host(&mut out, &FromHost::Ready(report)).unwrap();
    let Ok(Some(ToHost::Load(_))) = read_to_host(&mut input) else {
        return;
    };
    write_from_host(&mut out, &FromHost::Loaded).unwrap();
    if mode == "garbage" {
        out.write_all(&[0, 0, 0, 8, 255, 255, 255, 255, 255, 255, 255, 255])
            .unwrap();
        out.flush().unwrap();
        return;
    }
    while let Ok(Some(ToHost::Call { id, .. })) = read_to_host(&mut input) {
        let get = |url: &[u8], max: u32| FromHost::HttpGet {
            id,
            url: url.to_vec(),
            max_bytes: max,
        };
        let done = |id: u64, n: usize| FromHost::Done {
            id,
            result: Ok(CallOutput {
                response: vec![b'x'; n],
                log: String::new(),
                fuel_used: 0,
            }),
        };
        match mode.as_str() {
            "flood" => {
                for _ in 0..6 {
                    write_from_host(&mut out, &get(b"https://gifs.example.invalid/x", 100))
                        .unwrap();
                    let _ = read_to_host(&mut input);
                }
                write_from_host(&mut out, &done(id, 1)).unwrap();
            }
            "huge-body" => {
                write_from_host(&mut out, &get(b"https://gifs.example.invalid/x", u32::MAX))
                    .unwrap();
                let _ = read_to_host(&mut input);
                write_from_host(&mut out, &done(id, 1)).unwrap();
            }
            "big-url" => {
                write_from_host(&mut out, &get(&vec![b'a'; 5000], 100)).unwrap();
                let _ = read_to_host(&mut input);
                write_from_host(&mut out, &done(id, 1)).unwrap();
            }
            "wrong-id" => write_from_host(&mut out, &done(id + 7, 1)).unwrap(),
            "big-answer" => {
                let r = write_from_host(&mut out, &done(id, 300 * 1024));
                assert!(r.is_err());
                // The frame limit stops the process itself: leave without an answer.
                return;
            }
            _ => write_from_host(&mut out, &done(id, 1)).unwrap(),
        }
    }
}

#[cfg(not(unix))]
fn main() {}
