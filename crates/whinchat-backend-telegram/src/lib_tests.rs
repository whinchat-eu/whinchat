// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The backend against a fake `libtdjson` (`examples/fake_tdjson.rs`): a real
//! shared library, loaded with `dlopen`, that exports TDLib's C functions and
//! replays hand-written JSON transcripts (`tests/transcripts/`). So the
//! `dlopen` layer, the routing by `@client_id`, the request/answer matching by
//! `@extra` and the authorization flow run for real. **No real TDLib, no
//! network, no Telegram account**: what these tests prove is that this crate
//! sends the requests TDLib's documentation asks for and reads the shapes it
//! documents. They cannot prove that the real library behaves the same.
//! Every name and number is synthetic.
//!
//! A script is picked up by the next client the *calling thread* creates, so
//! every test runs on its own thread (`#[tokio::test]`, current thread) and
//! sets its script right before the call that starts a client.

use std::ffi::{CString, c_char, c_int};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};
use whinchat_protocol::{
    AccountId, Backend, ConversationId, ErrorKind, MessageId, ReactionAction, SecurityPolicy,
    SignInMethod, SignInOutcome, SignInPrompt,
};

use crate::backend::TelegramBackend;
use crate::core::{Env, Timing};
use crate::fake::TestKeyring;
use crate::proxy::ProxyPolicy;
use crate::secret::{CredentialSource, Credentials, FixedCredentials, SecretStore as _};
use crate::td::TdFactory;
use crate::tdjson::{self, Lib};
use crate::tests::Dir;

const HASH: &str = "0123456789abcdef0123456789abcdef";
const PHONE: &str = "+4915550000001";

// ---- the fake library ----

/// Builds the fake library (a no-op when it is fresh) and says where it is.
/// Asking cargo, not guessing the target folder: the build folder may be elsewhere.
fn build_example() -> PathBuf {
    static LIB: OnceLock<PathBuf> = OnceLock::new();
    LIB.get_or_init(|| {
        let mut cargo = std::process::Command::new(env!("CARGO"));
        cargo
            .args(["build", "--locked", "-p", "whinchat-backend-telegram"])
            .args(["--example", "fake_tdjson", "--message-format=json"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stderr(std::process::Stdio::inherit());
        if !cfg!(debug_assertions) {
            cargo.arg("--release");
        }
        let out = cargo.output().expect("cargo runs");
        assert!(out.status.success(), "the fake libtdjson did not build");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == "fake_tdjson")
            .flat_map(|m| m["filenames"].as_array().cloned().unwrap_or_default())
            .filter_map(|f| f.as_str().map(PathBuf::from))
            .find(|f| f.extension().is_some_and(|e| e == "so"))
            .expect("cargo names the fake libtdjson")
    })
    .clone()
}

type SetScript = unsafe extern "C" fn(*const c_char) -> c_int;
type LastClient = unsafe extern "C" fn() -> c_int;
type Requests = unsafe extern "C" fn(c_int) -> *const c_char;

struct Hooks {
    set_script: SetScript,
    last_client: LastClient,
    requests: Requests,
}

fn hooks() -> &'static Hooks {
    static H: OnceLock<Hooks> = OnceLock::new();
    H.get_or_init(|| {
        let path = CString::new(build_example().to_str().unwrap()).unwrap();
        // SAFETY: the same file the backend's own `dlopen` loads; the symbols
        // have the signatures of `examples/fake_tdjson.rs`.
        unsafe {
            let h = libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            assert!(!h.is_null(), "dlopen of the fake failed");
            let sym = |n: &str| {
                let n = CString::new(n).unwrap();
                let p = libc::dlsym(h, n.as_ptr());
                assert!(!p.is_null());
                p
            };
            Hooks {
                set_script: std::mem::transmute::<*mut libc::c_void, SetScript>(sym(
                    "fake_td_set_script",
                )),
                last_client: std::mem::transmute::<*mut libc::c_void, LastClient>(sym(
                    "fake_td_last_client",
                )),
                requests: std::mem::transmute::<*mut libc::c_void, Requests>(sym(
                    "fake_td_requests",
                )),
            }
        }
    })
}

/// One factory for the whole test process: the library has one receiver thread.
fn factory() -> TdFactory {
    static F: OnceLock<TdFactory> = OnceLock::new();
    F.get_or_init(|| {
        let lib = Lib::open_named(build_example().to_str().unwrap()).expect("the fake loads");
        tdjson::factory_for(lib).expect("the receiver starts")
    })
    .clone()
}

/// The script of the next client of this thread, put together from transcripts.
fn script(parts: &[Value]) -> Value {
    let mut start = Vec::new();
    let mut rules = Vec::new();
    for p in parts {
        if start.is_empty() {
            start = p["start"].as_array().cloned().unwrap_or_default();
        }
        rules.extend(p["rules"].as_array().cloned().unwrap_or_default());
    }
    json!({"start": start, "rules": rules})
}

fn transcript(name: &str) -> Value {
    let text = match name {
        "start_new" => include_str!("../tests/transcripts/start_new.json"),
        "start_stored" => include_str!("../tests/transcripts/start_stored.json"),
        "phone" => include_str!("../tests/transcripts/phone.json"),
        "code_plain" => include_str!("../tests/transcripts/code_plain.json"),
        "code_2fa" => include_str!("../tests/transcripts/code_2fa.json"),
        "password" => include_str!("../tests/transcripts/password.json"),
        "account" => include_str!("../tests/transcripts/account.json"),
        "chats" => include_str!("../tests/transcripts/chats.json"),
        _ => panic!("no transcript {name}"),
    };
    serde_json::from_str(text).expect("a transcript is JSON")
}

fn use_script(parts: &[Value]) {
    let text = CString::new(script(parts).to_string()).unwrap();
    // SAFETY: a NUL-terminated JSON text.
    assert_eq!(unsafe { (hooks().set_script)(text.as_ptr()) }, 1);
}

fn use_transcripts(names: &[&str]) {
    let parts: Vec<Value> = names.iter().map(|n| transcript(n)).collect();
    use_script(&parts);
}

/// The requests the client created last on this thread received.
fn requests() -> Vec<Value> {
    let h = hooks();
    // SAFETY: the hooks return a NUL-terminated JSON text valid until the next call.
    let text = unsafe {
        let id = (h.last_client)();
        std::ffi::CStr::from_ptr((h.requests)(id))
            .to_string_lossy()
            .into_owned()
    };
    serde_json::from_str(&text).expect("the fake returns JSON")
}

fn types() -> Vec<String> {
    requests()
        .iter()
        .map(|r| r["@type"].as_str().unwrap_or("?").to_string())
        .collect()
}

fn of_type(kind: &str) -> Vec<Value> {
    requests()
        .into_iter()
        .filter(|r| r["@type"] == kind)
        .collect()
}

// ---- the rig ----

struct Rig {
    dir: Dir,
    keyring: Arc<TestKeyring>,
}

fn timing() -> Timing {
    Timing {
        request: Duration::from_secs(10),
        step: Duration::from_secs(10),
        confirm: Duration::from_secs(5),
        poll: Duration::from_millis(10),
        transfer: Duration::from_secs(5),
    }
}

impl Rig {
    fn new() -> Self {
        Self {
            dir: Dir::new(),
            keyring: Arc::new(TestKeyring::default()),
        }
    }

    fn env(&self, proxy: Option<ProxyPolicy>) -> Env {
        let creds: Arc<dyn CredentialSource> = Arc::new(FixedCredentials(Some(
            Credentials::new(4242, HASH).unwrap(),
        )));
        Env {
            td: factory(),
            credentials: creds,
            key_store: self.keyring.clone(),
            root: Some(self.dir.0.clone()),
            timing: timing(),
            proxy,
        }
    }

    fn backend(&self) -> TelegramBackend {
        TelegramBackend::with_env("acct-1", self.env(None), SecurityPolicy::default()).unwrap()
    }
}

async fn begin(b: &TelegramBackend) -> SignInPrompt {
    b.begin_sign_in(
        SignInMethod::DeviceCode,
        whinchat_protocol::AccountKind::Personal,
    )
    .await
    .unwrap()
}

async fn next(b: &TelegramBackend, p: &SignInPrompt, input: &str) -> SignInPrompt {
    match b.continue_sign_in(p, input).await.unwrap() {
        SignInOutcome::Next(p) => p,
        SignInOutcome::Done(_) => panic!("another step was expected"),
    }
}

async fn done(b: &TelegramBackend, p: &SignInPrompt, input: &str) -> AccountId {
    match b.continue_sign_in(p, input).await.unwrap() {
        SignInOutcome::Done(a) => a.id,
        SignInOutcome::Next(_) => panic!("the sign-in should be complete"),
    }
}

fn kind_of<T: std::fmt::Debug>(r: Result<T, whinchat_protocol::Error>) -> ErrorKind {
    r.expect_err("an error").kind()
}

// ---- the sign-in ----

#[tokio::test]
async fn the_library_starts_the_sign_in_with_phone_code_and_password() {
    let rig = Rig::new();
    let b = rig.backend();
    use_transcripts(&["start_new", "phone", "code_2fa", "password", "account"]);
    let p = begin(&b).await;
    assert_eq!(p.user_code.as_deref(), Some("phone"));
    assert!(p.hint.is_empty() && p.expires_in_secs.is_none());

    let p = next(&b, &p, PHONE).await;
    assert_eq!(p.user_code.as_deref(), Some("code"));
    // The code_info's timeout is how long until the code can be sent again.
    assert_eq!(p.expires_in_secs, Some(60));

    let p = next(&b, &p, "12345").await;
    assert_eq!(p.user_code.as_deref(), Some("password"));
    assert_eq!(p.hint, "your first pet");

    let id = done(&b, &p, "correct horse").await;
    assert_eq!(id.0, "1000");
    assert_eq!(b.accounts().await.unwrap().len(), 1);

    // The requests TDLib's documentation asks for, in its order.
    let t = types();
    assert_eq!(t[0], "getOption", "the first request starts the client");
    let order: Vec<&str> = t
        .iter()
        .map(String::as_str)
        .filter(|t| {
            t.starts_with("setT")
                || t.starts_with("setA") && !t.starts_with("setAuto")
                || t.starts_with("check")
        })
        .collect();
    assert_eq!(
        order,
        [
            "setTdlibParameters",
            "setAuthenticationPhoneNumber",
            "checkAuthenticationCode",
            "checkAuthenticationPassword"
        ]
    );
    let params = &of_type("setTdlibParameters")[0];
    assert_eq!(params["api_id"], 4242);
    assert_eq!(params["use_test_dc"], false);
    // TDLib needs a version; it gets major and minor only, not the exact release.
    assert_eq!(params["application_version"], "0.1");
    // The key is 32 random bytes in base64; the database lies in the profile's folder.
    assert_eq!(
        params["database_encryption_key"].as_str().unwrap().len(),
        44
    );
    assert!(
        params["database_directory"]
            .as_str()
            .unwrap()
            .starts_with(rig.dir.0.to_str().unwrap())
    );
    // Every request that wants an answer carries an `@extra`.
    assert!(of_type("checkAuthenticationPassword")[0]["@extra"].is_u64());
    // The real key is kept in the keyring, not in a file.
    let key = rig.keyring.get().unwrap().unwrap();
    assert_eq!(params["database_encryption_key"], key);
    for f in walk(&rig.dir.0) {
        let bytes = std::fs::read(&f).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains(&key) && !text.contains("correct horse"),
            "{f:?}"
        );
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[tokio::test]
async fn a_wrong_code_and_a_wrong_password_keep_the_step() {
    let rig = Rig::new();
    let b = rig.backend();
    use_transcripts(&["start_new", "phone", "code_2fa", "password", "account"]);
    let p = begin(&b).await;
    let p = next(&b, &p, PHONE).await;

    assert_eq!(
        kind_of(b.continue_sign_in(&p, "00000").await),
        ErrorKind::InvalidInput
    );
    // Not digits: refused before it reaches TDLib.
    assert_eq!(
        kind_of(b.continue_sign_in(&p, "12a45").await),
        ErrorKind::InvalidInput
    );
    assert_eq!(of_type("checkAuthenticationCode").len(), 1);
    // The same prompt still works.
    let p = next(&b, &p, "12345").await;
    assert_eq!(
        kind_of(b.continue_sign_in(&p, "wrong horse").await),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind_of(b.continue_sign_in(&p, "").await),
        ErrorKind::InvalidInput
    );
    assert_eq!(done(&b, &p, "correct horse").await.0, "1000");

    // The wrong inputs do not appear in any error text.
    let e = b.continue_sign_in(&p, "wrong horse").await.unwrap_err();
    assert!(!e.message().contains("wrong horse"));
}

#[tokio::test]
async fn a_bad_phone_number_is_refused_and_can_be_corrected() {
    let rig = Rig::new();
    let b = rig.backend();
    use_transcripts(&["start_new", "phone", "code_plain", "account"]);
    let p = begin(&b).await;
    // Well-formed for us, refused by Telegram.
    assert_eq!(
        kind_of(b.continue_sign_in(&p, "+4999999999").await),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        kind_of(b.continue_sign_in(&p, "hello").await),
        ErrorKind::InvalidInput
    );
    let p = next(&b, &p, " +49 155 5000 0001 ").await;
    assert_eq!(done(&b, &p, "123 45").await.0, "1000");
}

#[tokio::test]
async fn a_flood_wait_is_rate_limiting_with_the_seconds() {
    let rig = Rig::new();
    let b = rig.backend();
    let flood = json!({"rules": [{"match": {"@type": "setAuthenticationPhoneNumber"}, "times": 1,
        "reply": [{"@type": "error", "code": 429,
            "message": "Too Many Requests: retry after 17", "$answer": true}]}]});
    use_script(&[
        transcript("start_new"),
        flood,
        transcript("phone"),
        transcript("code_plain"),
        transcript("account"),
    ]);
    let p = begin(&b).await;
    let e = b.continue_sign_in(&p, PHONE).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::RateLimited);
    assert!(e.message().contains("17 seconds"), "{}", e.message());
    // After the wait the same prompt is accepted.
    let p = next(&b, &p, PHONE).await;
    assert_eq!(done(&b, &p, "12345").await.0, "1000");
}

#[tokio::test]
async fn the_code_can_be_sent_again() {
    let rig = Rig::new();
    let b = rig.backend();
    use_transcripts(&["start_new", "phone", "code_plain", "account"]);
    let p = begin(&b).await;
    let p = next(&b, &p, PHONE).await;
    assert_eq!(p.expires_in_secs, Some(60));
    let again = next(&b, &p, "resend").await;
    assert_eq!(again.user_code.as_deref(), Some("code"));
    // The second code came by SMS with its own timeout.
    assert_eq!(again.expires_in_secs, Some(120));
    assert_eq!(of_type("resendAuthenticationCode").len(), 1);
    assert_eq!(of_type("checkAuthenticationCode").len(), 0);
    assert_eq!(done(&b, &again, "12345").await.0, "1000");
}

#[tokio::test]
async fn a_new_account_and_an_email_step_end_the_sign_in_clearly() {
    for state in [
        "authorizationStateWaitRegistration",
        "authorizationStateWaitEmailAddress",
        "authorizationStateWaitOtherDeviceConfirmation",
    ] {
        let rig = Rig::new();
        let b = rig.backend();
        let after_phone = json!({"rules": [{"match": {"@type": "setAuthenticationPhoneNumber"},
            "reply": [{"@type": "ok", "$answer": true},
                {"@type": "updateAuthorizationState", "authorization_state": {"@type": state}}]}]});
        use_script(&[transcript("start_new"), after_phone]);
        let p = begin(&b).await;
        let e = b.continue_sign_in(&p, PHONE).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::SignInBlocked, "{state}");
        assert!(!e.message().is_empty());
    }
}

#[tokio::test]
async fn a_refused_api_key_ends_the_sign_in_as_blocked() {
    let rig = Rig::new();
    // The API id of the script is 4242; this account has another one.
    let creds: Arc<dyn CredentialSource> =
        Arc::new(FixedCredentials(Some(Credentials::new(7, HASH).unwrap())));
    let mut env = rig.env(None);
    env.credentials = creds;
    let b = TelegramBackend::with_env("acct-1", env, SecurityPolicy::default()).unwrap();
    use_transcripts(&["start_new"]);
    let e = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::SignInBlocked);
    assert!(e.message().contains("API"), "{}", e.message());
}

#[tokio::test]
async fn hostile_updates_do_not_derail_the_sign_in() {
    let rig = Rig::new();
    let b = rig.backend();
    let noise = json!({"rules": [{"match": {"@type": "setAuthenticationPhoneNumber"},
    "reply": [
      {"@type": "ok", "$answer": true},
      {"@type": 5}, {"@type": null}, {}, {"x": [[[]]]},
      {"@type": "updateAuthorizationState"},
      {"@type": "updateAuthorizationState", "authorization_state": 7},
      {"@type": "updateAuthorizationState", "authorization_state": {"@type": "authorizationStateWaitCode", "code_info": {"timeout": -1}}},
      {"@type": "updateNewMessage", "message": null},
      {"@type": "updateNewMessage", "message": {"id": "x", "chat_id": {}, "content": 4}},
      {"@type": "updateChatReadInbox", "chat_id": "9", "unread_count": "many"},
      {"@type": "updateDeleteMessages", "chat_id": 1, "message_ids": "all", "is_permanent": true},
      {"@type": "updateUser", "user": {"id": 1e300}},
      {"@type": "updateConnectionState", "state": {"@type": "connectionStateReady", "@extra": 99}},
      {"@type": "ok", "@extra": 424242},
      {"@type": "error", "code": "x", "message": 5, "@extra": 424243}
    ]}]});
    use_script(&[
        transcript("start_new"),
        noise,
        transcript("code_plain"),
        transcript("account"),
    ]);
    let p = begin(&b).await;
    let p = next(&b, &p, PHONE).await;
    assert_eq!(p.user_code.as_deref(), Some("code"));
    assert_eq!(done(&b, &p, "12345").await.0, "1000");
}

// ---- stored sessions, restart, logout ----

#[tokio::test]
async fn a_stored_session_opens_again_with_the_same_key_and_no_prompt() {
    let rig = Rig::new();
    let first_key;
    {
        let b = rig.backend();
        use_transcripts(&["start_new", "phone", "code_plain", "account"]);
        let p = begin(&b).await;
        let p = next(&b, &p, PHONE).await;
        done(&b, &p, "12345").await;
        first_key = of_type("setTdlibParameters")[0]["database_encryption_key"].clone();
        assert!(first_key.is_string());
    }
    // A new process: a new backend over the same folder and keyring.
    let b = rig.backend();
    use_transcripts(&["start_stored", "account"]);
    let accounts = b.accounts().await.unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].display_name, "Demo User");
    let params = &of_type("setTdlibParameters")[0];
    assert_eq!(params["database_encryption_key"], first_key);
    assert!(of_type("setAuthenticationPhoneNumber").is_empty());
}

#[tokio::test]
async fn a_session_that_telegram_ended_asks_to_sign_in_again() {
    let rig = Rig::new();
    {
        let b = rig.backend();
        use_transcripts(&["start_new", "phone", "code_plain", "account"]);
        let p = begin(&b).await;
        let p = next(&b, &p, PHONE).await;
        done(&b, &p, "12345").await;
    }
    let b = rig.backend();
    use_transcripts(&["start_new"]);
    assert_eq!(kind_of(b.accounts().await), ErrorKind::SessionExpired);
}

#[tokio::test]
async fn logging_out_ends_the_session_and_removes_what_is_stored() {
    let rig = Rig::new();
    let b = rig.backend();
    use_transcripts(&["start_new", "phone", "code_plain", "account"]);
    let p = begin(&b).await;
    let p = next(&b, &p, PHONE).await;
    let id = done(&b, &p, "12345").await;
    assert!(rig.keyring.get().unwrap().is_some());
    b.sign_out(&id).await.unwrap();
    assert_eq!(of_type("logOut").len(), 1);
    assert!(rig.keyring.get().unwrap().is_none(), "the key is gone");
    assert!(
        walk(&rig.dir.0).is_empty(),
        "no database or marker is left: {:?}",
        walk(&rig.dir.0)
    );
    assert!(b.accounts().await.unwrap().is_empty());
}

// ---- what a signed-in account does ----

async fn signed_in(rig: &Rig) -> (TelegramBackend, AccountId) {
    let b = rig.backend();
    use_transcripts(&["start_new", "phone", "code_plain", "account", "chats"]);
    let p = begin(&b).await;
    let p = next(&b, &p, PHONE).await;
    let id = done(&b, &p, "12345").await;
    (b, id)
}

#[tokio::test]
async fn chats_history_and_writing_go_through_the_library() {
    let rig = Rig::new();
    let (b, me) = signed_in(&rig).await;
    // Reads need the chats loaded first.
    let chats = b.conversations(&me, 20).await.unwrap();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].title, "Alice Example");
    assert_eq!(chats[0].unread, 2);
    let t = types();
    let load = t.iter().position(|t| t == "loadChats").unwrap();
    let get = t.iter().position(|t| t == "getChats").unwrap();
    assert!(load < get, "loadChats before getChats: {t:?}");

    let chat = chats[0].id.clone();
    let history = b.messages(&me, &chat, 50).await.unwrap();
    let texts: Vec<&str> = history.iter().map(|m| m.text.as_str()).collect();
    // Oldest first, and the message the second page repeats is shown once.
    assert_eq!(texts, ["Hello from Alice", "Hi Alice"]);

    let mut events = b.events(&me).await.unwrap();
    b.send_message(&me, &chat, "sent").await.unwrap();
    let send = &of_type("sendMessage")[0];
    assert_eq!(send["chat_id"], 5000);
    assert_eq!(send["input_message_content"]["text"]["text"], "sent");
    // The confirmed message arrives as an event, once.
    let e = tokio::time::timeout(
        Duration::from_secs(5),
        futures::StreamExt::next(&mut events),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(matches!(e, whinchat_protocol::Event::Message(m) if m.text == "sent"));

    b.edit_message(&me, &chat, &MessageId("2097152".into()), "changed", &[])
        .await
        .unwrap();
    assert_eq!(
        of_type("editMessageText")[0]["input_message_content"]["text"]["text"],
        "changed"
    );
    b.react(
        &me,
        &chat,
        &MessageId("1048576".into()),
        "👍",
        ReactionAction::Add,
    )
    .await
    .unwrap();
    assert_eq!(
        of_type("addMessageReaction")[0]["reaction_type"]["emoji"],
        "👍"
    );
    b.delete_message(&me, &chat, &MessageId("2097152".into()))
        .await
        .unwrap();
    assert_eq!(of_type("deleteMessages")[0]["revoke"], true);
    b.mark_read(&me, &chat).await.unwrap();
    assert_eq!(of_type("viewMessages")[0]["message_ids"], json!([1048576]));
    let _ = ConversationId("x".into());
}

// ---- the proxy ----

#[tokio::test]
async fn the_proxy_is_set_before_the_person_is_asked_for_anything() {
    let rig = Rig::new();
    let proxy = ProxyPolicy::Http {
        host: "proxy.example.invalid".into(),
        port: 3128,
        credentials: None,
    };
    let b = TelegramBackend::with_env("acct-1", rig.env(Some(proxy)), SecurityPolicy::default())
        .unwrap();
    let add = json!({"rules": [{"match": {"@type": "addProxy", "enable": true}}]});
    use_script(&[transcript("start_new"), add, transcript("phone")]);
    let p = begin(&b).await;
    assert_eq!(p.user_code.as_deref(), Some("phone"));
    let t = types();
    let params = t.iter().position(|t| t == "setTdlibParameters").unwrap();
    let proxy = t.iter().position(|t| t == "addProxy").unwrap();
    assert!(params < proxy);
    let sent = &of_type("addProxy")[0];
    assert_eq!(sent["server"], "proxy.example.invalid");
    assert_eq!(sent["type"]["@type"], "proxyTypeHttp");
}

#[tokio::test]
async fn a_blocked_proxy_starts_nothing() {
    let rig = Rig::new();
    let b = TelegramBackend::with_env(
        "acct-1",
        rig.env(Some(ProxyPolicy::Blocked)),
        SecurityPolicy::default(),
    )
    .unwrap();
    // No client is created for this thread, so no script is picked up and
    // `last_client` would be another test's: the error comes before.
    let e = b
        .begin_sign_in(
            SignInMethod::DeviceCode,
            whinchat_protocol::AccountKind::Personal,
        )
        .await
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InsecureConnection);
}

#[tokio::test]
async fn direct_turns_a_stored_proxy_off() {
    let rig = Rig::new();
    let b = TelegramBackend::with_env(
        "acct-1",
        rig.env(Some(ProxyPolicy::Direct)),
        SecurityPolicy::default(),
    )
    .unwrap();
    let off = json!({"rules": [{"match": {"@type": "disableProxy"}}]});
    use_script(&[transcript("start_new"), off]);
    let p = begin(&b).await;
    assert_eq!(p.user_code.as_deref(), Some("phone"));
    assert_eq!(of_type("disableProxy").len(), 1);
}

/// The library that was checked is the library that is loaded: the loader is given the
/// descriptor of the checked file, so a path that is pointed elsewhere after the check
/// changes nothing.
#[cfg(target_os = "linux")]
#[test]
fn the_loader_gets_the_checked_file_not_the_path() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new();
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    let path = dir.0.join("libtdjson.so");
    std::fs::copy(build_example(), &path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let file = tdjson::check_library(&path, me).expect("a clean copy passes");
    // After the check, the path is replaced by something that is no library.
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, b"not a library").unwrap();
    assert!(
        Lib::open_named(path.to_str().unwrap()).is_err(),
        "the path now names a file that is not a library"
    );
    Lib::open_named(tdjson::proc_name(&file).to_str().unwrap())
        .expect("the descriptor still names the checked library");
}
