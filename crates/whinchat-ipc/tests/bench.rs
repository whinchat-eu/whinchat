//! Microbenchmark of the IPC layer. Prints numbers; asserts nothing.
//!
//! cargo test -p whinchat-ipc --release --test bench -- --ignored --nocapture
//!
//! With `BENCH_SECCOMP=1` the process first puts the host's system call
//! filter on itself (the same list as `whinchat-host`), to measure its cost.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use tokio::net::UnixStream;
use whinchat_ipc::supervisor::rss_kib;
use whinchat_ipc::testing::{FAKE_ACCOUNT, FakeBackend};
use whinchat_ipc::{
    ConnectOptions, ProcessBackendFactory, ProcessControl, RemoteBackend, ServeOptions, serve_with,
};
use whinchat_protocol::*;

fn pct(sorted: &[Duration], p: f64) -> Duration {
    sorted[((sorted.len() - 1) as f64 * p) as usize]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "benchmark: run by hand with --release"]
async fn ipc_numbers() {
    if std::env::var_os("BENCH_SECCOMP").is_some() {
        whinchat_sandbox::apply_seccomp_only(&whinchat_sandbox::SyscallSet::Host("talk".into()))
            .unwrap();
        println!("(system call filter of the host is on)");
    }
    let acct = AccountId(FAKE_ACCOUNT.into());
    let conv = ConversationId("c0".into());
    let backend = Arc::new(FakeBackend {
        list_size: 5000,
        ..FakeBackend::default()
    });
    let (a, b) = UnixStream::pair().unwrap();
    tokio::spawn(serve_with(backend, b, ServeOptions::default()));
    let r = RemoteBackend::connect(a, ConnectOptions::new("fake", "bench"))
        .await
        .unwrap();

    // Ping round trip.
    for _ in 0..200 {
        r.ping().await.unwrap();
    }
    let mut rtts = Vec::new();
    for _ in 0..5000 {
        rtts.push(r.ping().await.unwrap());
    }
    rtts.sort();
    println!(
        "ping round trip (in-process, socket pair): median {:?}, p99 {:?}",
        pct(&rtts, 0.5),
        pct(&rtts, 0.99)
    );
    let mut calls = Vec::new();
    for _ in 0..2000 {
        let t = Instant::now();
        r.presence(&acct).await.unwrap();
        calls.push(t.elapsed());
    }
    calls.sort();
    println!(
        "small call round trip (presence): median {:?}, p99 {:?}",
        pct(&calls, 0.5),
        pct(&calls, 0.99)
    );

    // A list of 5000 messages in chunks.
    let (mut first, mut total_ms, mut bytes) = (Vec::new(), Vec::new(), 0usize);
    for _ in 0..20 {
        bytes = 0;
        let t = Instant::now();
        let mut s = r.messages_chunked(&acct, &conv, 5000);
        let mut n = 0;
        let mut t_first = Duration::ZERO;
        while let Some(chunk) = s.next().await {
            let chunk = chunk.unwrap();
            if n == 0 {
                t_first = t.elapsed();
            }
            n += chunk.len();
            bytes += chunk.iter().map(|m| m.text.len()).sum::<usize>();
        }
        assert_eq!(n, 5000);
        first.push(t_first);
        total_ms.push(t.elapsed());
    }
    first.sort();
    total_ms.sort();
    let med = pct(&total_ms, 0.5);
    println!(
        "5000 messages in chunks of {}: first chunk after {:?}, all after {:?} ({:.0} messages/s, about {} KiB of text)",
        whinchat_ipc::wire::CHUNK_ITEMS,
        pct(&first, 0.5),
        med,
        5000.0 / med.as_secs_f64(),
        bytes / 1024
    );
    let t = Instant::now();
    assert_eq!(r.messages(&acct, &conv, 5000).await.unwrap().len(), 5000);
    println!("5000 messages collected into one Vec: {:?}", t.elapsed());

    // Child process: spawn to first response, and its memory.
    let host = env!("CARGO_BIN_EXE_ipc-fake-host");
    let mut starts = Vec::new();
    let mut rss = 0;
    for i in 0..10 {
        let f = ProcessBackendFactory::new("fake", host);
        let t = Instant::now();
        let b = f.create(&format!("bench{i}")).unwrap();
        b.accounts().await.unwrap();
        starts.push(t.elapsed());
        rss = f
            .process_id(&format!("bench{i}"))
            .and_then(rss_kib)
            .unwrap_or(0);
    }
    starts.sort();
    println!(
        "fake host: spawn to first response median {:?}, max {:?}; RSS {rss} KiB",
        pct(&starts, 0.5),
        starts[starts.len() - 1]
    );
}
