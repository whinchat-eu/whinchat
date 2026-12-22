//! The load test of the cache: synthetic accounts, conversations and messages go through the
//! real cache (encrypted log, index, search), then the program "restarts" on the files and the
//! numbers of the start, of the search and of the switching between conversations are printed as
//! `PERF` lines. Ignored by default (it writes hundreds of megabytes); `tools/perf-cache.sh`
//! runs it in an isolated environment. The size comes from the environment:
//! `WHINCHAT_PERF_ACCOUNTS`, `_CONVERSATIONS`, `_MESSAGES` (defaults: 10, 2000, 500000) and
//! `WHINCHAT_PERF_DIR` (required: a folder for the cache files, created by the test). The
//! fast tests at the end run in every `cargo test` on a small world.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::*;
use crate::core::synth::{Rng, Spec, World, account_key};

fn env_num(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Resident memory of this process, kB.
fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.split_whitespace().next()?.parse().ok())
        })
        .unwrap_or(0)
}

/// CPU time of all threads of this process, ms (clock tick 10 ms).
fn cpu_ms() -> u64 {
    let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else {
        return 0;
    };
    let after = stat.rsplit(')').next().unwrap_or_default();
    let f: Vec<&str> = after.split_whitespace().collect();
    let ticks: u64 = f.get(11).and_then(|v| v.parse().ok()).unwrap_or(0)
        + f.get(12).and_then(|v| v.parse().ok()).unwrap_or(0);
    ticks * 10
}

fn emit(name: &str, values: &str) {
    println!("PERF {name} {values}");
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// p50, p95 and the worst of some timings, as text.
fn spread(mut v: Vec<Duration>) -> String {
    if v.is_empty() {
        return "n=0".into();
    }
    v.sort();
    let at = |p: f64| ms(v[((v.len() as f64 - 1.0) * p) as usize]);
    format!(
        "n={} p50_ms={:.2} p95_ms={:.2} max_ms={:.2}",
        v.len(),
        at(0.5),
        at(0.95),
        ms(v[v.len() - 1])
    )
}

fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| {
            let p = e.path();
            if p.is_dir() {
                dir_bytes(&p)
            } else {
                e.metadata().map_or(0, |m| m.len())
            }
        })
        .sum()
}

fn config(dir: &Path, keys: &Arc<MemoryKeyStore>, now: i64) -> Config {
    Config {
        dir: dir.to_path_buf(),
        keys: keys.clone(),
        clock: Arc::new(move || now),
        max_indexed: env_num("WHINCHAT_PERF_BOUND", DEFAULT_MAX_INDEXED),
        max_days: None,
    }
}

/// Opens the cache on the files and waits until the index is built; the time it took.
fn restart(dir: &Path, keys: &Arc<MemoryKeyStore>, now: i64) -> (Cache, Duration, Duration) {
    let t0 = Instant::now();
    let cache = Cache::new(config(dir, keys, now));
    let created = t0.elapsed();
    let (tx, rx) = std::sync::mpsc::channel();
    cache.start_loading(move || {
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(1800))
        .expect("the index is built");
    (cache, created, t0.elapsed())
}

/// Stores the whole world through the cache, the way the program does (pages of messages).
fn fill(cache: &Cache, world: &World, page: usize) {
    for a in 0..world.spec.accounts {
        let key = account_key(a);
        cache.set_retention(&key, Retention::Forever);
        let list: Vec<_> = world
            .conversations_of(a)
            .map(|c| world.conversation(c))
            .collect();
        cache.store_conversations(&key, &list);
    }
    // Round robin over the conversations in pieces: the log gets the interleaved order of a
    // real run, not one conversation after the other.
    let mut next = vec![0usize; world.conversation_count()];
    loop {
        let mut any = false;
        for c in 0..world.conversation_count() {
            let from = next[c];
            if from >= world.messages_in(c) {
                continue;
            }
            any = true;
            let to = (from + page * 10).min(world.messages_in(c));
            for chunk_from in (from..to).step_by(page) {
                let chunk = world.messages(c, chunk_from, (chunk_from + page).min(to));
                cache.store_messages(&account_key(world.account_of(c)), &chunk);
            }
            next[c] = to;
        }
        if !any {
            break;
        }
    }
}

fn queries(world: &World, n: usize) -> Vec<String> {
    let vocab = crate::core::synth::vocabulary(world.spec.words);
    let mut rng = Rng::new(99);
    let mut out = vec![
        "gammaray".to_string(),
        "gamm".to_string(),
        "sud ecole".to_string(),
        "\"gammaray sud\"".to_string(),
    ];
    while out.len() < n {
        let w = |rng: &mut Rng| vocab[rng.below(vocab.len())].clone();
        out.push(match rng.below(3) {
            0 => w(&mut rng),
            1 => format!("{} {}", w(&mut rng), w(&mut rng)),
            _ => w(&mut rng)[..3.min(2 + rng.below(2))].to_string() + "a",
        });
    }
    out
}

#[test]
#[ignore = "load test, run by tools/perf-cache.sh"]
fn perf_cache_load() {
    let Some(dir) = std::env::var_os("WHINCHAT_PERF_DIR").map(PathBuf::from) else {
        panic!("set WHINCHAT_PERF_DIR to an empty scratch folder");
    };
    assert!(
        !dir.join("settings.json").exists(),
        "{} already holds a cache",
        dir.display()
    );
    let load = Spec::load_test();
    let spec = Spec {
        accounts: env_num("WHINCHAT_PERF_ACCOUNTS", load.accounts),
        conversations: env_num("WHINCHAT_PERF_CONVERSATIONS", load.conversations),
        messages: env_num("WHINCHAT_PERF_MESSAGES", load.messages),
        ..load
    };
    let now = spec.newest_ms + 3_600_000;
    let world = World::new(spec.clone());
    let cores = std::thread::available_parallelism().map_or(0, usize::from);
    let load_avg = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    emit(
        "setup",
        &format!(
            "accounts={} conversations={} messages={} bound={} cores={} loadavg=\"{}\"",
            spec.accounts,
            spec.conversations,
            spec.messages,
            env_num("WHINCHAT_PERF_BOUND", DEFAULT_MAX_INDEXED),
            cores,
            load_avg.trim()
        ),
    );
    let keys = Arc::new(MemoryKeyStore::default());

    // 1. Writing.
    let (rss0, cpu0) = (rss_kb(), cpu_ms());
    let t = Instant::now();
    {
        let cache = Cache::new(config(&dir, &keys, now));
        fill(&cache, &world, 100);
        cache.checkpoint();
        emit(
            "write",
            &format!(
                "wall_s={:.1} cpu_s={:.1} msgs_per_s={:.0} indexed={} rss_kb={}",
                t.elapsed().as_secs_f64(),
                (cpu_ms() - cpu0) as f64 / 1000.0,
                spec.messages as f64 / t.elapsed().as_secs_f64(),
                cache.indexed(),
                rss_kb()
            ),
        );
    }
    emit("disk", &format!("bytes={}", dir_bytes(&dir)));
    let _ = rss0;

    // 2. A new start on the files.
    let (rss1, cpu1) = (rss_kb(), cpu_ms());
    let (cache, created, ready) = restart(&dir, &keys, now);
    emit(
        "start",
        &format!(
            "new_ms={:.2} index_ready_s={:.2} cpu_s={:.2} indexed={} rss_before_kb={} rss_after_kb={} peak_kb={}",
            ms(created),
            ready.as_secs_f64(),
            (cpu_ms() - cpu1) as f64 / 1000.0,
            cache.indexed(),
            rss1,
            rss_kb(),
            peak_kb()
        ),
    );

    // 3. Search.
    let qs = queries(&world, 200);
    let filters = Filters::default();
    let mut times = Vec::new();
    let mut total = 0usize;
    for q in &qs {
        let t = Instant::now();
        let (found, _) = cache.search(q, &filters, 50);
        times.push(t.elapsed());
        total += found.total;
    }
    emit("search", &format!("{} hits_total={total}", spread(times)));
    let mut times = Vec::new();
    for q in qs.iter().take(50) {
        let one = Filters {
            accounts: vec![account_key(3)],
            ..Filters::default()
        };
        let t = Instant::now();
        let _ = cache.search(q, &one, 50);
        times.push(t.elapsed());
    }
    emit("search_one_account", &spread(times));

    // 4. Switching between conversations: the newest page of a random conversation.
    let mut rng = Rng::new(5);
    let mut times = Vec::new();
    for _ in 0..500 {
        let c = rng.below(world.conversation_count());
        let t = Instant::now();
        let list = cache.messages(
            &account_key(world.account_of(c)),
            &World::conversation_id(c),
            50,
        );
        times.push(t.elapsed());
        assert!(list.len() <= 50);
    }
    emit("switch_conversation", &spread(times));
    // The long conversation, in steps back (the scroll).
    let mut times = Vec::new();
    for step in 1..=20 {
        let t = Instant::now();
        let _ = cache.messages(&account_key(0), &World::conversation_id(0), 50 + step * 100);
        times.push(t.elapsed());
    }
    emit("long_conversation_window", &spread(times));
    let mut times = Vec::new();
    for j in (100..world.messages_in(0).saturating_sub(100))
        .step_by(997)
        .take(40)
    {
        let id = format!("{}-m{j}", World::conversation_id(0));
        let t = Instant::now();
        let _ = cache.around(&account_key(0), &World::conversation_id(0), &id, 20, 20);
        times.push(t.elapsed());
    }
    emit("around", &spread(times));
    let t = Instant::now();
    let _ = cache.mentions(&account_key(0), 200);
    emit("mentions", &format!("ms={:.2}", ms(t.elapsed())));
    let t = Instant::now();
    let list = cache.conversations(&account_key(0));
    emit(
        "conversation_list",
        &format!("n={} ms={:.2}", list.len(), ms(t.elapsed())),
    );
    let t = Instant::now();
    let keys_list: Vec<String> = (0..spec.accounts).map(account_key).collect();
    let _ = cache.status(&keys_list);
    emit("status", &format!("ms={:.2}", ms(t.elapsed())));
    let t = Instant::now();
    let _ = cache.people(&keys_list, "", 50);
    emit("people", &format!("ms={:.2}", ms(t.elapsed())));

    // 5. Search while the writer is busy (new messages arrive all the time).
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let (cache, stop, world_spec) = (cache.clone(), stop.clone(), spec.clone());
        std::thread::spawn(move || {
            let w = World::new(Spec {
                seed: 4242,
                ..world_spec
            });
            let mut n = 0usize;
            while !stop.load(Ordering::SeqCst) {
                let c = n % w.conversation_count();
                let mut m = w.messages(c, 0, 1);
                if let Some(m) = m.first_mut() {
                    m.id = whinchat_protocol::MessageId(format!("live-{n}"));
                    m.sent_at_ms = Some(now - 1000);
                }
                cache.store_messages(&account_key(w.account_of(c)), &m);
                n += 1;
            }
            n
        })
    };
    // Two seconds of searches next to the writer.
    let mut times = Vec::new();
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        for q in qs.iter().take(20) {
            let t = Instant::now();
            let _ = cache.search(q, &filters, 50);
            times.push(t.elapsed());
        }
    }
    stop.store(true, Ordering::SeqCst);
    let written = writer.join().unwrap_or(0);
    emit(
        "search_while_writing",
        &format!("{} live_msgs_written_in_2s={written}", spread(times)),
    );
    emit("end", &format!("rss_kb={} peak_kb={}", rss_kb(), peak_kb()));

    // 6. Search while the index is being built: the cost of a start for the first searches.
    drop(cache);
    let cache = Cache::new(config(&dir, &keys, now));
    let (tx, rx) = std::sync::mpsc::channel();
    cache.start_loading(move || {
        let _ = tx.send(());
    });
    let mut times = Vec::new();
    while rx.try_recv().is_err() && times.len() < 200 {
        let t = Instant::now();
        let _ = cache.search("gamma", &filters, 50);
        times.push(t.elapsed());
        std::thread::sleep(Duration::from_millis(20));
    }
    emit("search_while_building", &spread(times));
    let _ = rx.recv_timeout(Duration::from_secs(1800));
    drop(cache);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The highest resident memory of the process so far, kB.
fn peak_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("VmHWM:"))
                .and_then(|v| v.split_whitespace().next()?.parse().ok())
        })
        .unwrap_or(0)
}
