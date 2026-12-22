//! The load test of the state and the list models (what the interface thread does on every
//! change): 10 accounts with 200 conversations each, a conversation with thousands of messages
//! open. Ignored by default; `tools/perf-cache.sh` runs it and prints the `PERF` lines.
//! The plain tests at the end check that the numbers the test relies on are sane.

use std::time::{Duration, Instant};

use super::*;
use crate::core::rows::{ConvRow, MsgRow, Op, RowStore};
use crate::core::synth::{Rng, Spec, World, account_key};

fn emit(name: &str, values: &str) {
    println!("PERF {name} {values}");
}

fn spread(mut v: Vec<Duration>) -> String {
    v.sort();
    let at = |p: f64| v[((v.len() as f64 - 1.0) * p) as usize].as_secs_f64() * 1000.0;
    format!(
        "n={} p50_ms={:.3} p95_ms={:.3} max_ms={:.3}",
        v.len(),
        at(0.5),
        at(0.95),
        v[v.len() - 1].as_secs_f64() * 1000.0
    )
}

fn timed<R>(n: usize, mut f: impl FnMut(usize) -> R) -> Vec<Duration> {
    (0..n)
        .map(|i| {
            let t = Instant::now();
            std::hint::black_box(f(i));
            t.elapsed()
        })
        .collect()
}

fn kinds(ops: &[Op]) -> String {
    let n = |f: fn(&Op) -> bool| ops.iter().filter(|o| f(o)).count();
    format!(
        "ops={} reset={} remove={} insert={} changed={}",
        ops.len(),
        n(|o| matches!(o, Op::Reset)),
        n(|o| matches!(o, Op::Remove { .. })),
        n(|o| matches!(o, Op::Insert { .. })),
        n(|o| matches!(o, Op::Changed { .. }))
    )
}

/// A state with `accounts` running accounts and `per` conversations each.
fn big_state(accounts: usize, per: usize) -> (State, Vec<String>, World) {
    let world = World::new(Spec {
        accounts,
        conversations: accounts * per,
        messages: 0,
        ..Spec::load_test()
    });
    let mut s = state();
    let keys: Vec<String> = (0..accounts)
        .map(|a| add(&mut s, &format!("p{a}"), &format!("Synthetic {a}")))
        .collect();
    for (a, key) in keys.iter().enumerate() {
        let list = world
            .conversations_of(a)
            .map(|c| world.conversation(c))
            .collect();
        s.set_conversations(key, list);
    }
    (s, keys, world)
}

fn list_text(n: usize) -> Vec<whinchat_protocol::Message> {
    let world = World::new(Spec {
        accounts: 1,
        conversations: 1,
        messages: n,
        days: 30,
        ..Spec::load_test()
    });
    world.messages(0, 0, n)
}

#[test]
#[ignore = "load test, run by tools/perf-cache.sh"]
fn perf_state_load() {
    let (accounts, per) = (10, 200);
    let (mut s, keys, world) = big_state(accounts, per);
    let mut seen = RowStore::<ConvRow>::default();
    let first = s.conversation_rows();
    emit("convs_setup", &format!("rows={}", first.len()));
    seen.apply(&Op::Reset, &first);

    // The conversation list, as the model's refresh builds it.
    emit(
        "conversation_rows",
        &spread(timed(30, |_| s.conversation_rows())),
    );
    emit("accounts_rows", &spread(timed(30, |_| s.accounts_rows())));
    emit("snapshot", &spread(timed(30, |_| s.snapshot())));
    let rows = s.conversation_rows();
    emit("plan_unchanged", &spread(timed(30, |_| seen.plan(&rows))));

    // A message arrives in a quiet conversation: it moves to the top of the list.
    let now = world.spec.newest_ms + 60_000;
    let mut rng = Rng::new(3);
    let mut plan_times = Vec::new();
    let mut apply_times = Vec::new();
    let mut last_kinds = String::new();
    let mut resets = 0;
    for i in 0..30 {
        let a = rng.below(accounts);
        let c = world
            .conversations_of(a)
            .nth(50 + rng.below(100))
            .unwrap_or(0);
        let m = msg(
            &World::conversation_id(c),
            &format!("live{i}"),
            "synthetic live message",
            false,
            now + i64::from(u32::try_from(i).unwrap_or(0)),
        );
        let t = Instant::now();
        s.apply_event(&keys[a], Event::Message(m));
        apply_times.push(t.elapsed());
        let new = s.conversation_rows();
        let t = Instant::now();
        let ops = seen.plan(&new);
        plan_times.push(t.elapsed());
        resets += usize::from(ops.contains(&Op::Reset));
        last_kinds = kinds(&ops);
        for op in &ops {
            seen.apply(op, &new);
        }
        assert_eq!(seen.rows, new);
    }
    emit("apply_event_message", &spread(apply_times));
    emit("plan_after_message", &spread(plan_times));
    emit(
        "plan_after_message_kinds",
        &format!("resets_of_30={resets} last: {last_kinds}"),
    );

    // The open conversation: the model of the messages at several sizes.
    for n in [100usize, 1_000, 5_000, 10_000] {
        let (mut s, keys, _) = big_state(2, 5);
        let key = keys[0].clone();
        let conv_id = World::conversation_id(0);
        let job = s.select(&key, &conv_id).expect("selected");
        let mut loaded = list_text(n);
        for m in &mut loaded {
            m.conversation = ConversationId(conv_id.clone());
        }
        let t = Instant::now();
        s.set_history(&key, &job.conversation, &loaded);
        let set_history = t.elapsed();
        let mut store = RowStore::<MsgRow>::default();
        let t = Instant::now();
        let rows = s.message_rows();
        let build = t.elapsed();
        store.apply(&Op::Reset, &rows);
        // One message arrives at the end.
        let times = timed(20, |i| {
            s.apply_event(
                &key,
                Event::Message(msg(
                    &conv_id,
                    &format!("new{i}"),
                    "synthetic",
                    false,
                    now + 10_000 + i as i64,
                )),
            );
        });
        let rows_time = timed(20, |_| s.message_rows());
        let new = s.message_rows();
        let t = Instant::now();
        let ops = store.plan(&new);
        let plan = t.elapsed();
        emit(
            &format!("messages_{n}"),
            &format!(
                "set_history_ms={:.2} message_rows_first_ms={:.2} plan_after_20_new_ms={:.2} {} event: {} rows: {}",
                set_history.as_secs_f64() * 1000.0,
                build.as_secs_f64() * 1000.0,
                plan.as_secs_f64() * 1000.0,
                kinds(&ops),
                spread(times),
                spread(rows_time),
            ),
        );
        // The scroll: older pages are put before the oldest message.
        if n <= 5_000 {
            let held: Vec<_> = loaded[loaded.len() / 2..].to_vec();
            let (mut s, keys, _) = big_state(2, 5);
            let job = s.select(&keys[0], &conv_id).expect("selected");
            s.set_history(&keys[0], &job.conversation, &held);
            s.older_loaded(&keys[0], &job.conversation, 50, 50);
            let t = Instant::now();
            let older = s.begin_older(&keys[0], &conv_id);
            let begin = t.elapsed();
            if let Some(job) = older {
                let chunk = &loaded[..loaded.len() / 2];
                let t = Instant::now();
                s.prepend_older(&job, &chunk[chunk.len().saturating_sub(100)..]);
                let prepend = t.elapsed();
                emit(
                    &format!("older_page_{n}"),
                    &format!(
                        "begin_ms={:.3} prepend_100_ms={:.3}",
                        begin.as_secs_f64() * 1000.0,
                        prepend.as_secs_f64() * 1000.0
                    ),
                );
            }
        }
    }
}

/// The whole core with the scaled demo backend (`WHINCHAT_DEMO_SCALE`, set by the script):
/// start-up until the lists are there, switching between conversations, the upward scroll of
/// the longest one, and what the interface thread would do after every change.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "load test, run by tools/perf-cache.sh"]
async fn perf_core_scaled_demo() {
    use crate::core::demo::{DemoFactory, scale};
    let scale = scale::from_env().expect("set WHINCHAT_DEMO_SCALE, e.g. 10:200:25");
    let dir = temp_dir("perf-core");
    let config = CoreConfig {
        factories: vec![Arc::new(DemoFactory) as Arc<dyn BackendFactory>],
        paths: LocalPaths::beside(dir.join("gui.json"), Vec::new()),
        language_override: Some("en".into()),
        initial_store: Some(DemoFactory::seed()),
        ..CoreConfig::default()
    };
    let changes = Arc::new(AtomicUsize::new(0));
    let counter = changes.clone();
    let (rss0, cpu0) = (rss_kb(), cpu_ms());
    let t0 = Instant::now();
    let core = Core::start(
        &tokio::runtime::Handle::current(),
        config,
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    let expected = scale.accounts * scale.convs_per_account.min(50);
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(120);
        while !done() {
            assert!(Instant::now() < end, "timeout waiting for: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
        t0.elapsed()
    };
    let t_accounts = wait("accounts", &|| core.accounts_rows().len() == scale.accounts);
    let t_connected = wait("connected", &|| {
        core.accounts_rows().iter().all(|r| r.state == "connected")
    });
    let t_lists = wait("conversations", &|| {
        core.conversation_rows().len() >= expected
    });
    emit(
        "core_start",
        &format!(
            "accounts_ms={:.0} connected_ms={:.0} conversation_lists_ms={:.0} rows={} changes={} cpu_s={:.2} rss_before_kb={} rss_after_kb={}",
            t_accounts.as_secs_f64() * 1000.0,
            t_connected.as_secs_f64() * 1000.0,
            t_lists.as_secs_f64() * 1000.0,
            core.conversation_rows().len(),
            changes.load(Ordering::SeqCst),
            (cpu_ms() - cpu0) as f64 / 1000.0,
            rss0,
            rss_kb()
        ),
    );

    // The title search (P11): the loaded lists at once, then the services on demand.
    let titles: Vec<String> = core
        .conversation_rows()
        .iter()
        .step_by(7)
        .take(30)
        .map(|r| {
            r.title
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|q| q.chars().count() >= 3)
        .collect();
    let search_done = |q: &str, asked: bool| {
        serde_json::from_str::<serde_json::Value>(&core.snapshot().conv_search_json)
            .is_ok_and(|j| j["query"] == q && j["running"] == false && j["asked"] == asked)
    };
    let mut local = Vec::new();
    let mut server = Vec::new();
    for q in &titles {
        let t = Instant::now();
        core.dispatch(Command::Search {
            query: q.clone(),
            filters: String::new(),
        });
        wait("local title search", &|| search_done(q, false));
        local.push(t.elapsed());
        let t = Instant::now();
        core.dispatch(Command::SearchConversationsOnServer(q.clone()));
        wait("server title search", &|| search_done(q, true));
        server.push(t.elapsed());
    }
    core.dispatch(Command::ClearSearch);
    if !local.is_empty() {
        emit("conv_search_local", &spread(local));
        emit("conv_search_server", &spread(server));
    }

    // Scrolling the list to its end (P11): one page of every account per step, as the
    // interface asks when the list nears its end; what the model refresh does with it.
    let total = scale.accounts * scale.convs_per_account;
    let mut store = RowStore::<ConvRow>::default();
    let first = core.conversation_rows();
    for op in &store.plan(&first) {
        store.apply(op, &first);
    }
    let (mut steps, mut ui) = (Vec::new(), Vec::new());
    let mut held = first.len();
    while held < total && core.snapshot().conversations_more {
        let t = Instant::now();
        core.dispatch(Command::LoadMoreConversations);
        let end = Instant::now() + Duration::from_secs(10);
        while core.conversation_rows().len() <= held && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
        let took = t.elapsed();
        let t = Instant::now();
        let new = core.conversation_rows();
        for op in &store.plan(&new) {
            store.apply(op, &new);
        }
        ui.push(t.elapsed());
        if new.len() <= held {
            break;
        }
        steps.push(took);
        held = new.len();
    }
    if !steps.is_empty() {
        emit(
            "scroll_conversation_list",
            &format!(
                "rows_reached={held} of {total} step: {} ui_refresh: {} rss_kb={}",
                spread(steps),
                spread(ui),
                rss_kb()
            ),
        );
    }

    // What the interface thread builds after a change: the rows of the list, the snapshot.
    emit(
        "ui_conversation_rows",
        &spread(timed(30, |_| core.conversation_rows())),
    );
    emit("ui_snapshot", &spread(timed(30, |_| core.snapshot())));
    emit(
        "ui_accounts_rows",
        &spread(timed(30, |_| core.accounts_rows())),
    );

    // Switching between conversations: from the command to the rows of the conversation.
    let rows = core.conversation_rows();
    let mut times = Vec::new();
    for r in rows.iter().step_by((rows.len() / 40).max(1)).take(40) {
        let t = Instant::now();
        core.dispatch(Command::Select {
            account: r.account_id.clone(),
            conversation: r.conv_id.clone(),
        });
        wait("history", &|| {
            let s = core.snapshot();
            s.current_key == r.key && !core.message_rows().is_empty()
        });
        times.push(t.elapsed());
    }
    emit("switch_conversation", &spread(times));

    // The longest conversation (the first of the first account), scrolled upwards.
    let long_account = core.accounts_rows()[0].account_id.clone();
    let long_conv = World::conversation_id(0);
    let total = core
        .conversation_rows()
        .iter()
        .any(|r| r.account_id == long_account && r.conv_id == long_conv);
    if total {
        let key = conv_key(&long_account, &long_conv);
        core.dispatch(Command::Select {
            account: long_account.clone(),
            conversation: long_conv.clone(),
        });
        wait("long history", &|| {
            core.snapshot().current_key == key && !core.message_rows().is_empty()
        });
        let mut store = RowStore::<MsgRow>::default();
        let mut steps = Vec::new();
        let mut ui = Vec::new();
        let mut held = core.message_rows().len();
        for _ in 0..80 {
            let t = Instant::now();
            core.dispatch(Command::LoadOlder {
                account: long_account.clone(),
                conversation: long_conv.clone(),
            });
            let end = Instant::now() + Duration::from_secs(3);
            while core.message_rows().len() <= held && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(1));
            }
            let took = t.elapsed();
            // What the model refresh does with it.
            let t = Instant::now();
            let new = core.message_rows();
            let ops = store.plan(&new);
            for op in &ops {
                store.apply(op, &new);
            }
            let refresh = t.elapsed();
            if new.len() <= held {
                // The end of the history: the last step brought nothing, it is not a timing.
                break;
            }
            steps.push(took);
            ui.push(refresh);
            held = new.len();
        }
        emit(
            "scroll_long_conversation",
            &format!(
                "rows_reached={held} step: {} ui_refresh: {}",
                spread(steps),
                spread(ui)
            ),
        );
    }

    // Idle: the events of all accounts keep coming; what does that cost?
    let (c0, n0, t) = (cpu_ms(), changes.load(Ordering::SeqCst), Instant::now());
    std::thread::sleep(Duration::from_secs(10));
    emit(
        "idle_10s",
        &format!(
            "cpu_ms={} changes={} wall_s={:.1} rss_kb={} peak_kb={}",
            cpu_ms() - c0,
            changes.load(Ordering::SeqCst) - n0,
            t.elapsed().as_secs_f64(),
            rss_kb(),
            peak_kb()
        ),
    );
    core.shutdown();
}

fn rss_kb() -> u64 {
    status_kb("VmRSS:")
}

fn peak_kb() -> u64 {
    status_kb("VmHWM:")
}

fn status_kb(field: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix(field))
                .and_then(|v| v.split_whitespace().next()?.parse().ok())
        })
        .unwrap_or(0)
}

/// CPU time of all threads, ms (clock tick 10 ms).
fn cpu_ms() -> u64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let f: Vec<&str> = stat
        .rsplit(')')
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    let t = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    (t(11) + t(12)) * 10
}

// ---- tests that run every time ----

#[test]
fn a_big_state_lists_every_conversation_once() {
    let (s, _keys, _) = big_state(3, 40);
    let rows = s.conversation_rows();
    assert_eq!(rows.len(), 120);
    let keys: std::collections::HashSet<_> = rows.iter().map(|r| &r.key).collect();
    assert_eq!(keys.len(), 120);
    assert!(
        rows.windows(2)
            .all(|p| p[0].last_activity_ms >= p[1].last_activity_ms)
    );
    assert_eq!(account_key(0), "synth:acct0");
}
