//! A tiny backend process for the supervisor tests: serves the fake backend
//! on the inherited descriptor and crashes or freezes on command (see
//! `whinchat_ipc::testing`). Not installed or packaged.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    // The one-shot forms of the factory: nothing is listed; a removal leaves a
    // marker file when `FAKE_REMOVED_MARKER` names one (a test can see it ran).
    if args.iter().any(|a| a == "--list-profiles") {
        return;
    }
    if args.iter().any(|a| a == "--remove-profile") {
        if let Ok(marker) = std::env::var("FAKE_REMOVED_MARKER") {
            let _ = std::fs::write(marker, value("--profile").unwrap_or_default());
        }
        return;
    }
    let fd: i32 = value("--fd")
        .and_then(|v| v.parse().ok())
        .expect("--fd <n> is required");
    let profile = value("--profile").unwrap_or_default();
    // A start that fails, for the restart limit: the profile `dies-at-start`.
    if profile == "dies-at-start" {
        std::process::exit(3);
    }
    if profile == "noisy" {
        eprintln!("hello from the host");
        eprintln!("Authorization: Bearer abc.def");
        eprintln!("{}", "x".repeat(5000));
    }
    #[cfg(unix)]
    {
        // A current-thread runtime, so that `freeze` stops everything,
        // including the answers to pings.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async move {
            // SAFETY: the supervisor passes a descriptor that only this
            // process uses; it is taken over exactly once, here.
            let std_stream =
                unsafe { whinchat_ipc::fd::stream_from_inherited_fd(fd) }.expect("descriptor");
            let stream = tokio::net::UnixStream::from_std(std_stream).expect("stream");
            let opts = whinchat_ipc::ServeOptions {
                profile: Some(profile),
                ..Default::default()
            };
            // `FAKE_LIST_SIZE`: how many conversations and messages the fake has
            // (the supervisor's environment allowlist is widened by the test).
            let mut fake = whinchat_ipc::testing::FakeBackend::default();
            if let Some(n) = std::env::var("FAKE_LIST_SIZE")
                .ok()
                .and_then(|v| v.parse().ok())
            {
                fake.list_size = n;
            }
            let backend = std::sync::Arc::new(fake);
            let _ = whinchat_ipc::serve_with(backend, stream, opts).await;
        });
    }
}
