//! Interop with real web clients: one core of the end-to-end call tests (bob, with its sandboxed
//! media program and synthetic devices) is called by a web client in a headless Chromium (alice):
//! Element Web through the local Synapse (Element's one-to-one calls, `m.call.*`), and the Talk
//! web UI of the local Nextcloud (internal signalling). The browser's microphone is a generated
//! 440 Hz tone and its camera Chromium's moving test pattern; it measures what it receives with
//! `getStats()` and an `AnalyserNode` (`scripts/interop/shim.js`).
//!
//! Ignored by default; `scripts/interop-integration.sh` starts the instances, Element Web and the
//! browser image, and names the browser launcher (`WHINCHAT_INTEROP_BROWSER`). The test talks to
//! the browser through files in a work folder (`scripts/interop/browser.py`).

use std::process::{Child, Command as Process, Stdio};

use super::*;

/// The browser of one test, and the folder the test and the browser share.
struct Browser {
    launcher: PathBuf,
    work: PathBuf,
    child: Child,
    /// The prefix of the files of the call now: empty for the first, `2-` for the second.
    round: &'static str,
}

impl Browser {
    fn start(client: &str) -> Option<Self> {
        let (Some(launcher), Some(base)) = (
            std::env::var_os("WHINCHAT_INTEROP_BROWSER"),
            std::env::var_os("WHINCHAT_INTEROP_WORK"),
        ) else {
            assert!(!required(), "the interop browser is required but not there");
            eprintln!("skipped: no interop browser (scripts/interop-integration.sh)");
            return None;
        };
        let work = Path::new(&base).join(format!("{client}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).unwrap();
        let launcher = PathBuf::from(launcher);
        let child = Process::new("sh")
            .arg(&launcher)
            .args(["start", client])
            .arg(&work)
            .stdin(Stdio::null())
            .spawn()
            .expect("the browser launcher runs");
        Some(Self {
            launcher,
            work,
            child,
            round: "",
        })
    }

    fn put(&self, name: &str, text: &str) {
        let name = format!("{}{name}", self.round);
        let tmp = self.work.join(format!(".{name}.tmp"));
        std::fs::write(&tmp, text).unwrap();
        std::fs::rename(tmp, self.work.join(name)).unwrap();
    }

    /// What went wrong in the browser, if anything did.
    fn failed(&mut self) -> Option<String> {
        if let Ok(e) = std::fs::read_to_string(self.work.join("error")) {
            return Some(e);
        }
        match self.child.try_wait() {
            Ok(Some(status)) if !self.work.join("2-ended.json").exists() => {
                Some(format!("the browser stopped: {status}"))
            }
            _ => None,
        }
    }

    /// The file `name` the browser writes, within `secs`.
    async fn wait(&mut self, name: &str, secs: u64) -> String {
        let end = Instant::now() + Duration::from_secs(secs);
        let path = self.work.join(format!("{}{name}", self.round));
        loop {
            if let Ok(text) = std::fs::read_to_string(&path) {
                return text;
            }
            if let Some(e) = self.failed() {
                panic!("the browser failed (see {}): {e}", self.work.display());
            }
            assert!(
                Instant::now() < end,
                "timeout waiting for the browser: {name}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// What the browser receives and sends while `secs` pass.
    async fn measure(&mut self, what: &str, secs: f64) -> serde_json::Value {
        self.put(&format!("measure-{what}"), &secs.to_string());
        let text = self
            .wait(&format!("result-{what}.json"), secs as u64 + 30)
            .await;
        serde_json::from_str(&text).unwrap()
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // The browser's side of the story (its connections, a screenshot) before it goes.
            self.round = "";
            self.put("abort", "");
            let end = Instant::now() + Duration::from_secs(15);
            while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(100));
            }
            // shortcut: a copy for the developer; the script removes the state folder.
            if let Some(keep) = std::env::var_os("WHINCHAT_INTEROP_KEEP") {
                let _ = Process::new("cp")
                    .arg("-r")
                    .arg(&self.work)
                    .arg(keep)
                    .status();
            }
        }
        let _ = Process::new("sh")
            .arg(&self.launcher)
            .arg("stop")
            .arg(&self.work)
            .status();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn num(v: &serde_json::Value, path: &str) -> f64 {
    path.split('.')
        .fold(v, |v, k| &v[k])
        .as_f64()
        .unwrap_or_else(|| panic!("no number {path} in {v}"))
}

/// Who places the video call.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Caller {
    Browser,
    Whinchat,
}

/// A video call between the browser and `side` in `room`, placed by `caller` and answered by the
/// other; both directions carry the tone and pictures. Then `side` hangs up and the browser sees
/// the call end.
async fn call_and_check(web: &mut Browser, side: &Side, room: &str, caller: Caller) {
    let started = if caller == Caller::Browser {
        // The browser signs in and opens the room first.
        let end = Instant::now() + Duration::from_secs(300);
        while side.state(room) != Some(CallState::Ringing) {
            if let Some(e) = web.failed() {
                panic!("the browser failed (see {}): {e}", web.work.display());
            }
            assert!(
                Instant::now() < end,
                "timeout waiting for the browser's call"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let ring = side.calls(room).remove(0);
        assert_eq!(ring.direction, CallDirection::Incoming);
        assert_eq!(
            ring.kind,
            CallKind::Video,
            "the browser placed a video call"
        );
        side.command(CallCommand::Accept {
            account: side.account.clone(),
            call: ring.call,
            kind: CallKind::Video,
        });
        Instant::now()
    } else {
        // The browser says when it is in the room and waits for the call.
        web.wait("ready", 300).await;
        side.command(CallCommand::Start {
            account: side.account.clone(),
            conversation: room.to_string(),
            kind: CallKind::Video,
        });
        Instant::now()
    };
    let end =
        Instant::now() + Duration::from_secs(if caller == Caller::Browser { 40 } else { 120 });
    while side.state(room) != Some(CallState::Active) {
        if let Some(e) = web.failed() {
            panic!("the browser failed (see {}): {e}", web.work.display());
        }
        assert!(
            Instant::now() < end,
            "the call is not active: {:?}, log {:?}",
            side.calls(room)
                .iter()
                .map(|c| (c.state, c.route))
                .collect::<Vec<_>>(),
            side.outcomes(room)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let call = side.calls(room).remove(0);
    assert_eq!(call.kind, CallKind::Video);
    assert_eq!(
        call.direction,
        if caller == Caller::Browser {
            CallDirection::Incoming
        } else {
            CallDirection::Outgoing
        }
    );
    let ring_call = call.call;
    web.wait("connected", 60).await;
    eprintln!(
        "connected {:?} after the start or answer",
        started.elapsed()
    );

    // One direction at a time, as in the tests between two cores: the browser's echo canceller
    // takes out of its microphone what it plays, and both tones are 440 Hz. First Whinchat sends
    // the tone (the browser hears it), then Whinchat is silent and hears the browser's tone (the
    // browser hears silence).
    tone_of(side, Signal::Tone);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let web_tone = web.measure("tone", 4.0).await;
    tone_of(side, Signal::Silence);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (web_silence, heard) = tokio::join!(web.measure("silence", 4.0), side.hear(4.0));
    eprintln!("the browser while Whinchat sends the tone: {web_tone}");
    eprintln!("the browser while Whinchat is silent: {web_silence}");
    eprintln!("Whinchat hears the browser meanwhile: {heard:?}");

    // Pictures from the browser's camera, decoded in Whinchat's media program, and new ones.
    within(30, "a picture from the browser", || {
        !side
            .h
            .core
            .call_frame_url(&side.account, &ring_call)
            .is_empty()
    })
    .await;
    let first = side.h.core.call_frame_url(&side.account, &ring_call);
    within(10, "a newer picture from the browser", || {
        side.h.core.call_frame_url(&side.account, &ring_call) != first
    })
    .await;
    assert_eq!(side.probe.open_now(Slot::Camera), 1);

    // Browser to Whinchat: the tone, at about the level the browser sends (its own audio
    // processing (gain control, echo canceller) changes the file's -10 dBFS, `audio_out.level`).
    let sent = num(&web_silence, "audio_out.level") * 32768.0;
    assert!(heard.tone > 0.8, "Whinchat hears: {heard:?}");
    assert!(
        heard.rms > 300.0 && heard.rms > 0.5 * sent,
        "Whinchat hears: {heard:?}, sent {sent}"
    );
    assert!(heard.arrived > 0.8, "Whinchat hears: {heard:?}");
    // Whinchat to the browser: the tone, and silence when Whinchat is silent.
    assert!(num(&web_tone, "audio_in.packets") > 100.0, "{web_tone}");
    assert!(num(&web_tone, "analyser.tone") > 0.8, "{web_tone}");
    assert!(
        num(&web_tone, "analyser.rms") > 10.0 * num(&web_silence, "analyser.rms"),
        "tone {web_tone}, silence {web_silence}"
    );
    // The browser plays the stream out (`audio_in.level` from getStats stays 0 in the Talk web
    // UI though the analyser hears the tone, so the samples played out are checked instead).
    let played = |m: &serde_json::Value| num(m, "audio_in_stats.totalSamplesReceived");
    assert!(
        played(&web_silence) - played(&web_tone) > 48_000.0,
        "tone {web_tone}, silence {web_silence}"
    );
    assert_eq!(
        web_tone["audio_in"]["codecs"],
        serde_json::json!(["audio/opus"])
    );
    // Pictures both ways, VP8.
    assert!(
        num(&web_tone, "video_in.frames_decoded") > 10.0,
        "{web_tone}"
    );
    assert!(
        num(&web_silence, "video_in.frames_decoded") > 10.0,
        "{web_silence}"
    );
    assert!(
        num(&web_tone, "video_out.frames_encoded") > 10.0,
        "{web_tone}"
    );
    assert_eq!(
        web_tone["video_in"]["codecs"],
        serde_json::json!(["video/VP8"])
    );
    assert_eq!(
        web_tone["video_out"]["codecs"],
        serde_json::json!(["video/VP8"])
    );
    // The browser's media went through the local coturn (the only way out of its namespace).
    let route = web_tone["route"]["local"].to_string();
    assert!(route.contains("relay"), "{route}");

    side.command(CallCommand::Hangup {
        account: side.account.clone(),
        call: ring_call.clone(),
    });
    within(30, "the call is over", || side.calls(room).is_empty()).await;
    let log = side.outcomes(room);
    assert!(
        !log.is_empty()
            && log
                .iter()
                .all(|o| *o == LogOutcome::Ended(EndReason::Hangup)),
        "{log:?}"
    );
    web.wait("ended.json", 60).await;
    within(10, "devices and sockets are closed", || {
        !side.probe.any_open() && side.wire.open.load(Ordering::SeqCst) == 0
    })
    .await;
}

/// The browser calls `side`, then `side` calls the browser, in one browser session.
async fn both_ways(web: &mut Browser, side: &Side, room: &str) {
    call_and_check(web, side, room, Caller::Browser).await;
    web.round = "2-";
    call_and_check(web, side, room, Caller::Whinchat).await;
}

/// Video calls with Element Web through the local Synapse.
async fn with_element() {
    let i = instance!();
    logs();
    let Some(exe) = media_exe() else {
        assert!(
            !required(),
            "no whinchat-media below the test binary's folder"
        );
        return;
    };
    let Some(mut web) = Browser::start("element") else {
        return;
    };
    // A private room of the two (Element calls one to one in a room of two).
    let room = i.room_of_two().await;
    let seed = u64::from(std::process::id()) << 20;
    let mut b = matrix_side("interop-element", &i, "bob", &exe, seed + 3, Way::Udp);
    sign_in(&mut b, &i).await;
    let (h, account) = (&b.h, b.account.clone());
    within(60, "the room", || {
        h.core
            .conversation_rows()
            .iter()
            .any(|c| c.account_id == account && c.conv_id == room)
    })
    .await;
    web.put("room", &room);
    both_ways(&mut web, &b, &room).await;
}

/// Video calls with the Talk web UI of the local Nextcloud.
async fn with_talk() {
    let Some(ti) = super::super::talk::instance() else {
        assert!(!required(), "the Talk instance is required but not there");
        return;
    };
    logs();
    let Some(exe) = media_exe() else {
        assert!(
            !required(),
            "no whinchat-media below the test binary's folder"
        );
        return;
    };
    let Some(mut web) = Browser::start("talk") else {
        return;
    };
    let seed = u64::from(std::process::id()) << 20;
    let turn_port = std::env::var("WHINCHAT_CALL_TURN_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    let mut b = talk_side("interop-talk", &ti, "bob", &exe, seed + 4, (turn_port, 0));
    b.account = super::super::talk::sign_in_talk(&b.h, &ti, "bob").await;
    let direct = |s: &Side| {
        s.h.core
            .conversation_rows()
            .into_iter()
            .find(|c| c.account_id == s.account && c.kind == "direct")
            .map(|c| c.conv_id)
    };
    within(90, "bob's direct conversation", || direct(&b).is_some()).await;
    let room = direct(&b).unwrap();
    within(30, "the account is connected", || {
        b.h.core
            .accounts_rows()
            .into_iter()
            .any(|r| r.account_id == b.account && r.state == "connected")
    })
    .await;
    web.put("room", &room);
    both_ways(&mut web, &b, &room).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the interop instances (scripts/interop-integration.sh)"]
async fn element_web_and_whinchat_call_each_other_with_video_and_both_hear_and_see() {
    with_element().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the interop instances (scripts/interop-integration.sh)"]
async fn the_talk_web_ui_and_whinchat_call_each_other_with_video_and_both_hear_and_see() {
    with_talk().await;
}
