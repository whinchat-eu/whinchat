//! `whinchat-media`: the sandboxed program behind voice and video calls. It reads commands on
//! standard input and writes events on standard output (`whinchat_media::proto`), applies the
//! `media` sandbox profile before it reads the first byte, and refuses to run when the system
//! cannot enforce it. It has no file, no socket and no way to start anything: the interface owns
//! the devices and every network socket.

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use std::io::{BufWriter, Write};
    use std::process::ExitCode;
    use std::time::{Duration, Instant};

    use whinchat_media::frame::{FrameReader, encode};
    use whinchat_media::proto::{Command, Event, PROTOCOL_VERSION};
    use whinchat_media::server::sleep_until;
    use whinchat_media::{MediaServer, SyntheticEngine};

    std::panic::set_hook(Box::new(|info| {
        // Where, never what: a message could carry bytes of a peer.
        let at = info
            .location()
            .map_or_else(String::new, |l| format!("{}:{}", l.file(), l.line()));
        eprintln!("whinchat-media: internal error at {at}");
    }));
    // Only standard input and output: a descriptor leaked by the parent would stay usable.
    // SAFETY: first thing in `main`; nothing was opened and no thread exists yet.
    unsafe { whinchat_sandbox::close_inherited_fds(None) };
    // SAFETY: nothing else runs yet; the process is single-threaded.
    unsafe { whinchat_sandbox::scrub_env(&["WHINCHAT_SANDBOX"], &[]) };
    let report = match whinchat_sandbox::Profile::media().apply() {
        Ok(r) => r,
        Err(e) => {
            // Fail closed: no sandbox, no call.
            eprintln!("whinchat-media: {e}");
            return ExitCode::from(3);
        }
    };

    let mut out = BufWriter::new(std::io::stdout().lock());
    let mut send = |events: &[Event]| -> bool {
        for e in events {
            let Ok(bytes) = encode(e) else {
                return false;
            };
            if out.write_all(&bytes).is_err() {
                return false;
            }
        }
        out.flush().is_ok()
    };
    if !send(&[Event::Ready {
        protocol: PROTOCOL_VERSION,
        sandbox: report,
    }]) {
        return ExitCode::from(4);
    }

    let mut server = MediaServer::new(SyntheticEngine::new());
    let mut reader = FrameReader::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let now = Instant::now();
        let wait = sleep_until(server.next_deadline(), now, Duration::from_secs(1));
        let mut fd = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        // Rounded up: waking a hair late is fine, spinning is not.
        let ms = i32::try_from(wait.as_millis() + 1).unwrap_or(1000);
        // SAFETY: `fd` is a valid `pollfd` for the one entry we pass.
        let ready = unsafe { libc::poll(&raw mut fd, 1, ms) };
        if ready < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return ExitCode::from(4);
        }
        if ready > 0 && fd.revents != 0 {
            // SAFETY: `buf` is a live buffer of the length passed.
            let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
            match n {
                0 => return ExitCode::SUCCESS,
                n if n < 0 => {
                    if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                        return ExitCode::from(4);
                    }
                }
                n => {
                    reader.feed(&buf[..n as usize]);
                    loop {
                        match reader.next_frame::<Command>() {
                            Ok(Some(command)) => {
                                let events = server.handle(command, Instant::now());
                                if !send(&events) {
                                    return ExitCode::from(4);
                                }
                                if server.is_shutdown() {
                                    return ExitCode::SUCCESS;
                                }
                            }
                            Ok(None) => break,
                            Err(_) => {
                                eprintln!("whinchat-media: bad command stream");
                                return ExitCode::from(4);
                            }
                        }
                    }
                }
            }
        }
        let events = server.tick(Instant::now());
        if !events.is_empty() && !send(&events) {
            return ExitCode::from(4);
        }
    }
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("whinchat-media: Unix only");
    std::process::ExitCode::from(2)
}
