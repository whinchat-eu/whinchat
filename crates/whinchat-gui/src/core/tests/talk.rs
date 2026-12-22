//! The core with a real Nextcloud Talk backend next to a fake one, against the
//! local test instance (`scripts/talk-instance.sh`; run with
//! `sh scripts/talk-integration.sh`). Ignored by default; without the
//! instance's env file they skip. The instance's own CA is trusted by the Talk
//! factory of these tests only. The sign-in runs the real Login Flow v2; the
//! test plays the browser (`curl`) and agrees with an app password of the
//! synthetic test user. Nothing here touches the user's config or keyring:
//! profile files go to a temporary folder, the sign-ins stay in memory.

use std::collections::HashMap;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command as Process, Stdio};

use whinchat_backend_selfhosted::TalkBackend;
use whinchat_backend_selfhosted::test_support::{TestFactory, backend};
use whinchat_protocol::AccountId;

use super::*;
use crate::core::rows::{AccountRow, ConvRow};

#[derive(Clone)]
pub(super) struct Instance {
    pub(super) url: String,
    ca_path: String,
    pub(super) ca: Vec<u8>,
    users: HashMap<String, (String, String)>,
    /// The account passwords: only to ask for a fresh app password.
    passwords: HashMap<String, String>,
}

/// The instance's settings, or `None` (the test skips) without its env file.
pub(super) fn instance() -> Option<Instance> {
    let path: std::path::PathBuf = std::env::var_os("WHINCHAT_TALK_ENV").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/talk-instance/talk.env"),
        Into::into,
    );
    instance_at(&path)
}

/// The settings in the env file at `path` (its users: `WHINCHAT_TALK_USERS`, else alice and bob).
pub(super) fn instance_at(path: &Path) -> Option<Instance> {
    let Ok(text) = std::fs::read_to_string(path) else {
        eprintln!("skipped: no Talk test instance env file");
        return None;
    };
    let vars: HashMap<&str, &str> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .collect();
    let ca_path = (*vars.get("WHINCHAT_TALK_CA")?).to_string();
    let names: Vec<&str> = vars
        .get("WHINCHAT_TALK_USERS")
        .map_or_else(|| vec!["alice", "bob"], |u| u.split(',').collect());
    let users = names
        .iter()
        .map(|u| {
            let k = u.to_uppercase();
            let user = vars.get(format!("WHINCHAT_TALK_{k}_USER").as_str())?;
            let pw = vars.get(format!("WHINCHAT_TALK_{k}_APP_PASSWORD").as_str())?;
            Some((u.to_string(), ((*user).to_string(), (*pw).to_string())))
        })
        .collect::<Option<_>>()?;
    let passwords = names
        .iter()
        .map(|u| {
            let k = u.to_uppercase();
            let pw = vars.get(format!("WHINCHAT_TALK_{k}_PASSWORD").as_str())?;
            Some((u.to_string(), (*pw).to_string()))
        })
        .collect::<Option<_>>()?;
    Some(Instance {
        passwords,
        url: (*vars.get("WHINCHAT_TALK_URL")?).to_string(),
        ca: std::fs::read(&ca_path).ok()?,
        ca_path,
        users,
    })
}

macro_rules! instance {
    () => {
        match instance() {
            Some(i) => i,
            None => return,
        }
    };
}

impl Instance {
    /// A Talk backend of a test user, to act as the other person.
    fn login(&self, name: &str) -> (TalkBackend, AccountId) {
        let (user, pw) = &self.users[name];
        let b = backend(
            &format!("it-{name}"),
            &self.url,
            SecurityPolicy::default(),
            Some(&self.ca),
            Some((user, pw)),
        )
        .unwrap();
        (b, AccountId(user.clone()))
    }

    /// Whether the conversation `token` has a call running, as `name` sees it (`None`: no
    /// answer). A call of an earlier test that ended without hanging up stays until the
    /// server drops its sessions.
    pub(super) fn room_has_call(&self, name: &str, token: &str) -> Option<bool> {
        use std::io::Write;
        let (user, pw) = &self.users[name];
        let quoted = |v: &str| v.replace('\\', "\\\\").replace('"', "\\\"");
        let mut child = Process::new("curl")
            .args(["-sS", "--cacert", &self.ca_path, "-K", "-"])
            .args([
                "-H",
                "OCS-APIRequest: true",
                "-H",
                "Accept: application/json",
            ])
            .arg(format!(
                "{}/ocs/v2.php/apps/spreed/api/v4/room/{token}",
                self.url
            ))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("curl is installed");
        // Secrets go through stdin, never through the arguments.
        let config = format!("user = \"{}\"\n", quoted(&format!("{user}:{pw}")));
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(config.as_bytes());
        }
        let out = child.wait_with_output().ok()?;
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        v["ocs"]["data"]["hasCall"].as_bool()
    }

    /// The person agrees to the login flow `flow_url` in the browser: the
    /// instance's page for the alternative login with an app password. That
    /// password is handed to the client, which revokes it when it signs out, so
    /// it is a fresh one, not the test user's from the env file.
    fn agree(&self, flow_url: &str, name: &str) {
        let user = &self.users[name].0;
        let dir = temp_dir(&format!("talk-agree-{}", std::process::id()));
        let jar = dir.join("jar");
        let curl = |args: &[&str], config: Option<String>| {
            let mut cmd = Process::new("curl");
            cmd.args(["-sS", "--cacert", &self.ca_path, "-b"])
                .arg(&jar)
                .arg("-c")
                .arg(&jar)
                .args(args)
                .stdin(if config.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .stdout(Stdio::piped());
            let mut child = cmd.spawn().expect("curl is installed");
            if let Some(config) = config {
                use std::io::Write;
                // Secrets go through stdin, never through the arguments.
                child
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(config.as_bytes())
                    .unwrap();
            }
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "curl failed");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let quoted = |v: &str| v.replace('\\', "\\\\").replace('"', "\\\"");
        let fresh = curl(
            &[
                "-K",
                "-",
                "-H",
                "OCS-APIRequest: true",
                "-H",
                "Accept: application/json",
                &format!("{}/ocs/v2.php/core/getapppassword", self.url),
            ],
            Some(format!(
                "user = \"{}\"\n",
                quoted(&format!("{user}:{}", self.passwords[name]))
            )),
        );
        let pw = serde_json::from_str::<serde_json::Value>(&fresh)
            .ok()
            .and_then(|v| v["ocs"]["data"]["apppassword"].as_str().map(str::to_string))
            .expect("the instance hands out an app password");
        assert!(
            flow_url.starts_with(&self.url),
            "the flow page lies on the instance"
        );
        let page = curl(&["-L", flow_url], None);
        let state = attribute(&page, "id=\"initial-state-core-loginFlowAuth\" value=\"")
            .and_then(|b| base64(&b))
            .and_then(|j| serde_json::from_slice::<serde_json::Value>(&j).ok())
            .and_then(|v| v["stateToken"].as_str().map(str::to_string))
            .expect("the flow page has a state token");
        let request = attribute(&page, "data-requesttoken=\"").expect("the page has a CSRF token");
        let field = |k: &str, v: &str| format!("data-urlencode = \"{k}={}\"\n", quoted(v));
        // `.as_str()`: a dependency (decancer) adds `Add` impls for `String`, which
        // makes `String + &String` ambiguous.
        let config = field("stateToken", &state)
            + field("user", user).as_str()
            + field("password", &pw).as_str()
            + field("requesttoken", &request).as_str();
        let code = curl(
            &[
                "-K",
                "-",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                &format!("{}/login/v2/apptoken", self.url),
            ],
            Some(config),
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(code, "200", "the instance accepted the agreement");
    }
}

/// The value after `prefix` up to the next quote.
fn attribute(text: &str, prefix: &str) -> Option<String> {
    let rest = &text[text.find(prefix)? + prefix.len()..];
    Some(rest[..rest.find('"')?].to_string())
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|&c| c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn unique(what: &str) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    format!("{what} {}-{}", std::process::id(), t.as_nanos())
}

/// Like `until_ok`, for the real server (seconds, not milliseconds).
async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(
            std::time::Instant::now() < end,
            "timeout waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The snapshot once `done` holds (it needs the real server, so it takes seconds).
async fn wait_for(h: &Harness, done: impl Fn(&Snapshot) -> bool) -> Snapshot {
    eventually("a snapshot", || done(&h.core.snapshot())).await;
    h.core.snapshot()
}

/// The files below `dir`, recursively.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// A core with the fake backend `corp` (profile `p1`, a conversation with 3
/// unread messages, a classical TLS connection) and the real Talk backend.
fn start_both(name: &str, i: &Instance) -> (Harness, Arc<TestFactory>, Arc<FakeFactory>) {
    let fake = FakeFactory::new(&["p1"]);
    *fake.setup.lock().unwrap() = Some(Box::new(|f| {
        let mut c2 = conv("c2", "Demo Charlie", Some(3_000));
        c2.unread = 3;
        *f.convs.lock().unwrap() = vec![conv("c1", "Demo Bravo", Some(1_000)), c2];
    }));
    let dir = temp_dir(name);
    let talk = Arc::new(TestFactory::new(dir.join("talk"), Some(&i.ca)).unwrap());
    let h = {
        let talk = talk.clone();
        start_in(dir, &fake, move |config, _| {
            config.factories.push(talk.clone());
            config.paths.profile_dir = Some(Arc::new(move |backend, profile| {
                (backend == "talk" && !profile.is_empty()).then(|| talk.profile_file(profile))
            }));
        })
    };
    (h, talk, fake)
}

/// Signs in to Talk as `user` through the core and returns the account id.
pub(super) async fn sign_in_talk(h: &Harness, i: &Instance, user: &str) -> String {
    h.send(Command::BeginSignIn {
        backend: "talk".into(),
        kind: AccountKind::Personal,
        browser: true,
        server: i.url.clone(),
    });
    let s = wait_for(h, |s| {
        s.sign_in_state == "waiting" || s.sign_in_state == "failed"
    })
    .await;
    assert_eq!(s.sign_in_state, "waiting", "{}", s.error_text);
    assert_eq!(s.sign_in_backend, "talk");
    let (url, copy, user) = (s.sign_in_url.clone(), i.clone(), user.to_string());
    tokio::task::spawn_blocking(move || copy.agree(&url, &user))
        .await
        .unwrap();
    let s = wait_for(h, |s| {
        s.sign_in_state == "done" || s.sign_in_state == "failed"
    })
    .await;
    assert_eq!(s.sign_in_state, "done", "{}", s.error_text);
    s.last_added_account
}

fn account_row(h: &Harness, id: &str) -> Option<AccountRow> {
    h.core
        .accounts_rows()
        .into_iter()
        .find(|r| r.account_id == id)
}

fn conv_row(h: &Harness, account: &str, title: &str) -> Option<ConvRow> {
    h.core
        .conversation_rows()
        .into_iter()
        .find(|c| c.account_id == account && c.title == title)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Talk test instance"]
async fn talk_and_a_second_backend_run_side_by_side() {
    let i = instance!();
    let (h, talk, fake) = start_both("talk-both", &i);
    h.ready(&["p1"]).await;
    let alice = sign_in_talk(&h, &i, "alice").await;
    let profile = alice.strip_prefix("talk:").unwrap().to_string();

    // Two accounts of two backends, each with its own id; the sign-in is stored.
    assert_eq!(h.account_ids().len(), 2);
    assert!(alice.starts_with("talk:acct-") && alice != "corp:p1");
    assert_eq!(account_row(&h, &alice).unwrap().backend, "talk");
    assert_eq!(account_row(&h, "corp:p1").unwrap().backend, "corp");
    assert!(talk.has_sign_in(&profile) && talk.profile_file(&profile).exists());
    assert_eq!(talk.profiles(), vec![profile.clone()]);
    assert!(
        fake.made().len() == 1,
        "the fake backend was not asked to sign in"
    );

    // The Talk conversations load next to the fake ones, under their own account ids.
    eventually("Talk rooms", || {
        conv_row(&h, &alice, "Demo Group").is_some()
    })
    .await;
    let rows = h.core.conversation_rows();
    for title in ["Demo Group", "Demo Public", "Demo bob"] {
        assert!(conv_row(&h, &alice, title).is_some(), "{title}");
    }
    assert!(conv_row(&h, "corp:p1", "Demo Charlie").is_some());
    let mut keys: Vec<_> = rows.iter().map(|c| c.key.clone()).collect();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), rows.len(), "every conversation key is unique");
    assert!(
        rows.iter()
            .all(|c| c.account_id == alice || c.account_id == "corp:p1")
    );
    assert_eq!(
        conv_row(&h, &alice, "Demo Group").unwrap().kind,
        "group",
        "the Talk room kinds map"
    );

    // Sending to a Talk room from the composer account arrives for the other user.
    let group = conv_row(&h, &alice, "Demo Group").unwrap();
    h.select(&alice, &group.conv_id);
    wait_for(&h, |s| s.current_account_id == alice).await;
    // Let the history load and the read marker settle first: a read marker
    // that is set while the person's own message is sent could trail behind it,
    // and the room would then count that message as unread.
    eventually("history", || !h.core.message_rows().is_empty()).await;
    h.idle().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let text = unique("gui to talk");
    h.send(send_cmd(&alice, &group.conv_id, &text));
    eventually("confirmed", || {
        h.core
            .message_rows()
            .iter()
            .any(|m| m.text == text && m.from_me && !m.pending && !m.failed)
    })
    .await;
    let (bob, bob_id) = i.login("bob");
    let room = bob
        .conversations(&bob_id, 100)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.title == "Demo Group")
        .unwrap()
        .id;
    let seen = bob.messages(&bob_id, &room, 20).await.unwrap();
    assert!(
        seen.iter().any(|m| m.text == text && !m.from_me),
        "bob reads the message through the backend API"
    );

    // Unread counts are per account: a message from bob in a room that is not
    // selected raises Talk's counts and leaves the fake account alone.
    let fake_unread = account_row(&h, "corp:p1").unwrap().unread;
    assert_eq!(fake_unread, 3);
    h.select("corp:p1", "c1");
    wait_for(&h, |s| s.current_account_id == "corp:p1").await;
    eventually("Talk is settled", || {
        conv_row(&h, &alice, "Demo Group").is_some_and(|c| c.unread == 0)
    })
    .await;
    let ping = unique("bob to alice");
    bob.send_message(&bob_id, &room, &ping).await.unwrap();
    eventually("unread", || {
        conv_row(&h, &alice, "Demo Group").is_some_and(|c| c.unread == 1)
    })
    .await;
    // The account's count is the sum of its rooms; other rooms (Talk's own
    // announcements) may change it on their own, so it is not compared to a past value.
    eventually("the account's count", || {
        let sum = |a: &str| {
            h.core
                .conversation_rows()
                .iter()
                .filter(|c| c.account_id == a)
                .map(|c| c.unread)
                .sum::<u32>()
        };
        account_row(&h, &alice).unwrap().unread == sum(&alice) && sum(&alice) >= 1
    })
    .await;
    assert_eq!(account_row(&h, "corp:p1").unwrap().unread, fake_unread);
    assert_eq!(
        conv_row(&h, "corp:p1", "Demo Charlie").unwrap().unread,
        3,
        "the fake conversation keeps its own count"
    );
    eventually("the total", || {
        let rows = h.core.accounts_rows();
        h.core.snapshot().all_unread == rows.iter().map(|r| r.unread).sum::<u32>()
            && rows.len() == 2
    })
    .await;
    // Reading it in the interface clears it on the server too.
    h.select(&alice, &group.conv_id);
    eventually("read", || {
        conv_row(&h, &alice, "Demo Group").is_some_and(|c| c.unread == 0)
            && h.core.message_rows().iter().any(|m| m.text == ping)
    })
    .await;

    // Security per account: Talk is TLS 1.3 with the post-quantum key exchange
    // and no end-to-end encryption; the fake account says something else.
    let details = |account: &str| -> serde_json::Value {
        serde_json::from_str(&h.core.security_details(account, "")).unwrap()
    };
    eventually("security of Talk", || {
        details(&alice)["known"] == true && details("corp:p1")["known"] == true
    })
    .await;
    let (t, f) = (details(&alice), details("corp:p1"));
    eprintln!("Talk transport: {}", t["transport"]);
    assert_eq!(t["transport"]["secure"], true);
    assert_eq!(t["transport"]["tlsVersion"], "TLS 1.3");
    assert_eq!(t["transport"]["keyExchange"], "X25519MLKEM768");
    assert_eq!(t["transport"]["postQuantum"], true, "shown as quantum safe");
    assert_eq!(t["transport"]["host"], "localhost");
    assert_eq!(t["e2e"]["enabled"], false);
    assert_eq!(t["e2e"]["verification"], "notApplicable");
    assert_eq!(
        t["level"], "encrypted",
        "no end-to-end encryption: not more than encrypted"
    );
    assert_eq!(f["transport"]["keyExchange"], "X25519");
    assert_eq!(f["transport"]["postQuantum"], false);
    assert_eq!(f["transport"]["host"], "chat.example.invalid");
    assert_eq!(account_row(&h, &alice).unwrap().level, "encrypted");
    assert_eq!(
        conv_row(&h, &alice, "Demo Group").unwrap().level,
        "encrypted"
    );
    // Capabilities are the Talk backend's: a calendar (CalDAV), reactions,
    // attachments, read receipts and presence; no calls, typing or link previews.
    let row = account_row(&h, &alice).unwrap();
    assert_eq!(
        row.caps,
        [true, false, true, true, true, false, true, false],
        "{:?}",
        row.caps
    );
    assert!(account_row(&h, "corp:p1").unwrap().caps[0]);

    // The own CA is trusted by the Talk factory only: a backend without it
    // does not get through, while the account of the factory with it runs.
    let (user, pw) = &i.users["alice"];
    let untrusted = backend(
        "it-untrusted",
        &i.url,
        SecurityPolicy::default(),
        None,
        Some((user, pw)),
    )
    .unwrap();
    assert_eq!(
        untrusted
            .conversations(&AccountId(user.clone()), 1)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::Network
    );
    assert!(account_row(&h, &alice).unwrap().state != "offline");

    // Removing the Talk account removes its sign-in and profile file, not the other account.
    h.send(Command::SignOut(alice.clone()));
    eventually("signed out", || account_row(&h, &alice).is_none()).await;
    eventually("profile removed", || {
        !talk.has_sign_in(&profile) && !talk.profile_file(&profile).exists()
    })
    .await;
    assert!(talk.profiles().is_empty());
    assert!(account_row(&h, "corp:p1").is_some());
    assert!(
        h.core
            .conversation_rows()
            .iter()
            .all(|c| c.account_id == "corp:p1")
    );
    h.idle().await;
    assert_eq!(h.core.snapshot().error_text, "");

    // deleteAllLocalData leaves nothing: sign in again, then wipe.
    let again = sign_in_talk(&h, &i, "alice").await;
    let again_profile = again.strip_prefix("talk:").unwrap().to_string();
    assert_ne!(again_profile, profile, "a new profile name per sign-in");
    eventually("rooms again", || {
        conv_row(&h, &again, "Demo Group").is_some()
    })
    .await;
    h.send(Command::SetTheme("dark".into()));
    until_ok("files", || {
        h.dir.join("gui.json").exists()
            && h.dir.join("gui-accounts.json").exists()
            && talk.profile_file(&again_profile).exists()
    })
    .await;
    h.idle().await;
    h.send(Command::DeleteAllLocalData);
    eventually("wiped", || {
        let s = h.core.snapshot();
        !s.signed_in && !s.busy
    })
    .await;
    assert_eq!(h.core.snapshot().error_text, "");
    assert!(h.core.accounts_rows().is_empty() && h.core.conversation_rows().is_empty());
    assert!(!talk.has_sign_in(&again_profile) && talk.profiles().is_empty());
    assert_eq!(files(&h.dir), Vec::<PathBuf>::new(), "no file is left");
}

/// A server that counts the connections made to it and answers none.
fn counting_listener() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            seen.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    (address, count)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the Talk test instance"]
async fn a_plain_http_talk_server_is_blocked_unless_the_person_allows_it() {
    let i = instance!();
    let (http, connections) = counting_listener();

    // A new sign-in to an http:// address is refused before anything is sent.
    let (h, talk, _) = start_both("talk-http-signin", &i);
    h.ready(&["p1"]).await;
    h.send(Command::BeginSignIn {
        backend: "talk".into(),
        kind: AccountKind::Personal,
        browser: true,
        server: http.clone(),
    });
    let s = wait_for(&h, |s| s.sign_in_state == "failed").await;
    assert!(s.error_text.contains("not protected"), "{}", s.error_text);
    assert_eq!(h.account_ids(), ["corp:p1"]);
    assert!(talk.profiles().is_empty());
    h.idle().await;

    // A sign-in that an earlier run kept for an http:// server comes up
    // blocked, with allow_unprotected off, and sends nothing.
    let dir = temp_dir("talk-http-stored");
    let talk = Arc::new(TestFactory::new(dir.join("talk"), Some(&i.ca)).unwrap());
    talk.seed("acct-plainhttp", &http, "demo-user", "demo-not-a-secret")
        .unwrap();
    let fake = FakeFactory::new(&[]);
    let h = {
        let talk = talk.clone();
        start_in(dir, &fake, move |config, _| config.factories.push(talk))
    };
    let id = "talk:acct-plainhttp";
    eventually("blocked", || {
        account_row(&h, id).is_some_and(|r| r.state == "blocked")
    })
    .await;
    let row = account_row(&h, id).unwrap();
    assert!(!row.allow_unprotected);
    assert_eq!(row.level, "unprotected");
    assert!(row.error_text.contains("blocked"), "{}", row.error_text);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        connections.load(Ordering::SeqCst),
        0,
        "nothing was sent to the http server"
    );

    // Allowed by the person, the connection is tried.
    h.send(Command::SetAllowUnprotected(id.into(), true));
    eventually("connection tried", || {
        connections.load(Ordering::SeqCst) > 0
    })
    .await;
    assert!(account_row(&h, id).unwrap().allow_unprotected);
}
