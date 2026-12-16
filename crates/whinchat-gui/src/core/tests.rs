//! Tests of the state, the hub and the contract's JSON shape, with a fake
//! backend that a test scripts.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use whinchat_protocol::{
    Account, AccountId, AccountKind, Backend, BoxFuture, BoxStream, Capabilities, ConnectionState,
    Conversation, ConversationId, ConversationKind, DataSheet, Error, ErrorKind, Event, Message,
    MessageId, Presence, Result, SecurityInfo, SecurityPolicy, Sender, SignInMethod, SignInPrompt,
};

use super::settings::{Settings, temp_dir};
use super::state::{State, presence_from_name, presence_name};
use super::{Command, Core, SettingsStore, Snapshot, ids};

// ---- the fake backend ----

type Gate<T> = Mutex<Option<oneshot::Receiver<T>>>;

struct Fake {
    id: &'static str,
    accounts: Mutex<std::result::Result<Vec<Account>, ErrorKind>>,
    convs: Mutex<Vec<Conversation>>,
    history: Mutex<HashMap<String, Vec<Message>>>,
    send_result: Mutex<Option<ErrorKind>>,
    send_gate: Gate<()>,
    presence: Mutex<Presence>,
    calls: Mutex<Vec<String>>,
    events_tx: Mutex<Option<mpsc::UnboundedSender<Event>>>,
    prompt: Mutex<SignInPrompt>,
    begin_error: Mutex<Option<ErrorKind>>,
    complete_gate: Gate<std::result::Result<Account, ErrorKind>>,
}

fn account(id: &str, name: &str) -> Account {
    Account {
        id: AccountId(id.into()),
        display_name: name.into(),
        kind: AccountKind::Personal,
        active: true,
    }
}

fn conv(id: &str, title: &str, at: Option<i64>) -> Conversation {
    Conversation {
        id: ConversationId(id.into()),
        title: title.into(),
        kind: ConversationKind::Direct,
        last_activity_ms: at,
        preview: None,
        muted: false,
        unread: 0,
    }
}

fn msg(conversation: &str, id: &str, text: &str, from_me: bool, at: i64) -> Message {
    Message {
        id: MessageId(id.into()),
        conversation: ConversationId(conversation.into()),
        sender: Sender {
            id: None,
            name: if from_me { "Demo Alpha" } else { "Demo Bravo" }.into(),
        },
        text: text.into(),
        sent_at_ms: Some(at),
        attachments: Vec::new(),
        from_me,
    }
}

impl Fake {
    fn new(id: &'static str) -> Arc<Self> {
        Arc::new(Self {
            id,
            accounts: Mutex::new(Ok(vec![account("a1", "Demo Alpha")])),
            convs: Mutex::new(vec![
                conv("c1", "Demo Bravo", Some(1_000)),
                conv("c2", "Demo Charlie", Some(3_000)),
            ]),
            history: Mutex::new(HashMap::from([(
                "c1".to_string(),
                vec![
                    msg("c1", "m1", "one", false, 10),
                    msg("c1", "m2", "two", true, 20),
                ],
            )])),
            send_result: Mutex::new(None),
            send_gate: Mutex::new(None),
            presence: Mutex::new(Presence::Busy),
            calls: Mutex::new(Vec::new()),
            events_tx: Mutex::new(None),
            prompt: Mutex::new(SignInPrompt {
                id: 7,
                method: SignInMethod::DeviceCode,
                url: "https://sign-in.example/device".into(),
                user_code: Some("ABCD-1234".into()),
                expires_in_secs: Some(60),
                needs_response: false,
            }),
            begin_error: Mutex::new(None),
            complete_gate: Mutex::new(None),
        })
    }

    fn signed_out(id: &'static str) -> Arc<Self> {
        let f = Self::new(id);
        *f.accounts.lock().unwrap() = Err(ErrorKind::NotSignedIn);
        f
    }

    fn log(&self, call: impl Into<String>) {
        self.calls.lock().unwrap().push(call.into());
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn emit(&self, event: Event) {
        let tx = self.events_tx.lock().unwrap();
        tx.as_ref()
            .expect("events() was called")
            .send(event)
            .unwrap();
    }

    fn has_events(&self) -> bool {
        self.events_tx.lock().unwrap().is_some()
    }

    fn gate_complete(&self) -> oneshot::Sender<std::result::Result<Account, ErrorKind>> {
        let (tx, rx) = oneshot::channel();
        *self.complete_gate.lock().unwrap() = Some(rx);
        tx
    }
}

impl Backend for Fake {
    fn id(&self) -> &'static str {
        self.id
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn data_sheet(&self) -> DataSheet {
        DataSheet {
            backend: self.id.into(),
            flows: Vec::new(),
        }
    }
    fn security<'a>(
        &'a self,
        _: &'a AccountId,
        _: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>> {
        Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "x")) })
    }
    fn set_security_policy<'a>(
        &'a self,
        _: &'a AccountId,
        _: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }
    fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>> {
        Box::pin(async move {
            self.log("accounts");
            self.accounts
                .lock()
                .unwrap()
                .clone()
                .map_err(|k| Error::new(k, "x"))
        })
    }
    fn begin_sign_in(
        &self,
        method: SignInMethod,
        kind: AccountKind,
    ) -> BoxFuture<'_, Result<SignInPrompt>> {
        Box::pin(async move {
            self.log(format!("begin {method:?} {kind:?}"));
            if let Some(k) = *self.begin_error.lock().unwrap() {
                return Err(Error::new(k, "x"));
            }
            Ok(self.prompt.lock().unwrap().clone())
        })
    }
    fn complete_sign_in<'a>(
        &'a self,
        _: &'a SignInPrompt,
        response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>> {
        Box::pin(async move {
            self.log(format!("complete {response:?}"));
            let rx = self.complete_gate.lock().unwrap().take().expect("scripted");
            match rx.await {
                Ok(Ok(account)) => {
                    *self.accounts.lock().unwrap() = Ok(vec![account.clone()]);
                    Ok(account)
                }
                Ok(Err(k)) => Err(Error::new(k, "x")),
                Err(_) => Err(Error::new(ErrorKind::Service, "gone")),
            }
        })
    }
    fn sign_out<'a>(&'a self, _: &'a AccountId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log("sign_out");
            *self.accounts.lock().unwrap() = Err(ErrorKind::NotSignedIn);
            Ok(())
        })
    }
    fn conversations<'a>(
        &'a self,
        _: &'a AccountId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        Box::pin(async move {
            self.log(format!("conversations {limit}"));
            Ok(self.convs.lock().unwrap().clone())
        })
    }
    fn messages<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        Box::pin(async move {
            self.log(format!("messages {conversation} {limit}"));
            Ok(self
                .history
                .lock()
                .unwrap()
                .get(&conversation.0)
                .cloned()
                .unwrap_or_default())
        })
    }
    fn send_message<'a>(
        &'a self,
        _: &'a AccountId,
        conversation: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("send {conversation} {text}"));
            let gate = self.send_gate.lock().unwrap().take();
            if let Some(g) = gate {
                let _ = g.await;
            }
            match *self.send_result.lock().unwrap() {
                Some(k) => Err(Error::new(k, "x")),
                None => Ok(()),
            }
        })
    }
    fn presence<'a>(&'a self, _: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
        Box::pin(async move {
            self.log("presence");
            Ok(*self.presence.lock().unwrap())
        })
    }
    fn set_presence<'a>(
        &'a self,
        _: &'a AccountId,
        presence: Option<Presence>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("set_presence {presence:?}"));
            *self.presence.lock().unwrap() = presence.unwrap_or(Presence::Available);
            Ok(())
        })
    }
    fn events<'a>(&'a self, _: &'a AccountId) -> BoxFuture<'a, Result<BoxStream<'static, Event>>> {
        Box::pin(async move {
            self.log("events");
            let (tx, rx) = mpsc::unbounded_channel();
            *self.events_tx.lock().unwrap() = Some(tx);
            let stream =
                futures::stream::unfold(
                    rx,
                    |mut rx| async move { rx.recv().await.map(|e| (e, rx)) },
                );
            Ok(Box::pin(stream) as BoxStream<'static, Event>)
        })
    }
}

// ---- helpers ----

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Harness {
    core: Arc<Core>,
    changes: Arc<AtomicUsize>,
    dir: std::path::PathBuf,
}

fn start(name: &str, backends: &[&Arc<Fake>]) -> Harness {
    start_with(name, backends, |_| {})
}

fn start_with(
    name: &str,
    backends: &[&Arc<Fake>],
    prepare: impl FnOnce(&mut SettingsStore),
) -> Harness {
    let dir = temp_dir(name);
    let mut store = SettingsStore {
        path: Some(dir.join("gui.json")),
        language_override: Some("en".into()),
        ..SettingsStore::default()
    };
    prepare(&mut store);
    let changes = Arc::new(AtomicUsize::new(0));
    let counter = changes.clone();
    let list: Vec<Arc<dyn Backend>> = backends
        .iter()
        .map(|b| Arc::clone(*b) as Arc<dyn Backend>)
        .collect();
    let core = Core::start(
        &tokio::runtime::Handle::current(),
        list,
        store,
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    Harness { core, changes, dir }
}

/// Polls until `done` holds (at most about three seconds).
async fn until_ok(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..1500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("timeout waiting for: {what}");
}

impl Harness {
    async fn until(&self, what: &str, done: impl Fn(&Snapshot) -> bool) -> Snapshot {
        until_ok(what, || done(&self.core.snapshot())).await;
        self.core.snapshot()
    }

    /// Loaded and the event stream is connected.
    async fn ready(&self, fake: &Fake) {
        until_ok("events", || fake.has_events()).await;
        fake.emit(Event::Connection(ConnectionState::Connected));
        self.until("connected", |s| {
            s.connection == "connected" && s.presence != "unknown"
        })
        .await;
    }

    fn send(&self, c: Command) {
        self.core.dispatch(c);
    }
}

fn json(s: &str) -> Vec<Value> {
    serde_json::from_str::<Value>(s)
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

fn conv_ids(s: &Snapshot) -> Vec<String> {
    json(&s.conversations_json)
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect()
}

fn messages_of(s: &Snapshot) -> Vec<Value> {
    json(&s.messages_json)
}

// ---- state and reducer ----

#[test]
fn presence_names_map_both_ways() {
    for (name, p) in [
        ("available", Presence::Available),
        ("busy", Presence::Busy),
        ("dnd", Presence::DoNotDisturb),
        ("away", Presence::Away),
        ("brb", Presence::BeRightBack),
        ("offline", Presence::Offline),
    ] {
        assert_eq!(presence_from_name(name), Some(p));
        assert_eq!(presence_name(p), name);
    }
    assert_eq!(presence_from_name("auto"), None);
    assert_eq!(presence_from_name("Busy"), None);
    assert_eq!(presence_name(Presence::Unknown), "unknown");
}

fn loaded_state() -> State {
    let mut s = State::new(&["fake-a", "fake-b"], "en", "system");
    s.set_accounts(0, vec![account("a1", "Demo Alpha")]);
    s.set_accounts(1, vec![account("b1", "Demo Beta")]);
    s.set_conversations(
        0,
        vec![conv("c1", "Old", Some(1_000)), conv("c2", "Never", None)],
    );
    s.set_conversations(
        1,
        vec![
            conv("c1", "Newest", Some(9_000)),
            conv("c9", "Mid", Some(5_000)),
        ],
    );
    s
}

fn titles(s: &State) -> Vec<String> {
    json(&s.snapshot().conversations_json)
        .iter()
        .map(|c| c["title"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn conversations_merge_over_backends_newest_first_with_unique_ids() {
    let s = loaded_state();
    assert_eq!(titles(&s), ["Newest", "Mid", "Old", "Never"]);
    let snap = s.snapshot();
    let all = conv_ids(&snap);
    assert_eq!(all, ["1:c1", "1:c9", "0:c1", "0:c2"]);
    let backends: Vec<_> = json(&snap.conversations_json)
        .iter()
        .map(|c| c["backend"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(backends, ["fake-b", "fake-b", "fake-a", "fake-a"]);
    // Every id decodes to its backend and raw id.
    assert_eq!(ids::decode(&all[0]), Some((1, "c1")));
    let accounts = json(&snap.accounts_json);
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0]["id"], "0:a1");
    assert_eq!(accounts[1]["id"], "1:b1");
    assert!(snap.signed_in);
}

#[test]
fn message_events_count_unread_and_resort() {
    let mut s = loaded_state();
    // Not selected: unread +1, preview and time updated, list resorted.
    assert!(!s.apply_event(
        0,
        Event::Message(msg("c1", "x1", "hello there", false, 20_000))
    ));
    assert!(!s.apply_event(0, Event::Message(msg("c1", "x2", "again", false, 21_000))));
    // Own messages do not count.
    assert!(!s.apply_event(0, Event::Message(msg("c2", "x3", "mine", true, 22_000))));
    let list = json(&s.snapshot().conversations_json);
    assert_eq!(list[0]["id"], "0:c2");
    assert_eq!(list[0]["unread"], 0);
    assert_eq!(list[0]["preview"], "mine");
    assert_eq!(list[1]["id"], "0:c1");
    assert_eq!(list[1]["unread"], 2);
    assert_eq!(list[1]["preview"], "again");
    assert_eq!(list[1]["lastActivityMs"], 21_000);
    // The same raw id in the other backend is untouched.
    assert_eq!(list[2]["id"], "1:c1");
    assert_eq!(list[2]["unread"], 0);
}

#[test]
fn muted_conversations_still_count() {
    let mut s = loaded_state();
    let mut quiet = conv("q", "Quiet", Some(1));
    quiet.muted = true;
    s.set_conversations(0, vec![quiet]);
    s.apply_event(0, Event::Message(msg("q", "m", "ping", false, 5)));
    let list = json(&s.snapshot().conversations_json);
    let q = list.iter().find(|c| c["id"] == "0:q").unwrap();
    assert_eq!(
        (q["unread"].clone(), q["muted"].clone()),
        (json!(1), json!(true))
    );
}

#[test]
fn unknown_conversation_asks_for_a_reload_and_keeps_the_unread() {
    let mut s = loaded_state();
    assert!(s.apply_event(0, Event::Message(msg("new", "n1", "hi", false, 30_000))));
    s.set_conversations(0, vec![conv("new", "Fresh", Some(30_000))]);
    let list = json(&s.snapshot().conversations_json);
    let fresh = list.iter().find(|c| c["id"] == "0:new").unwrap();
    assert_eq!(fresh["unread"], 1);
}

#[test]
fn selected_conversation_appends_without_duplicates_and_stays_read() {
    let mut s = loaded_state();
    s.apply_event(0, Event::Message(msg("c1", "x0", "before", false, 500)));
    assert_eq!(s.select("0:c1"), Some((0, ConversationId("c1".into()))));
    let snap = s.snapshot();
    assert_eq!(snap.current_conversation, "0:c1");
    assert_eq!(snap.current_title, "Old");
    assert_eq!(json(&snap.conversations_json)[2]["unread"], 0);
    s.set_history(
        0,
        &ConversationId("c1".into()),
        &[msg("c1", "m1", "one", false, 10)],
    );
    let incoming = msg("c1", "m2", "two", false, 20);
    s.apply_event(0, Event::Message(incoming.clone()));
    s.apply_event(0, Event::Message(incoming));
    // An edit replaces in place.
    s.apply_event(0, Event::Message(msg("c1", "m2", "two, edited", false, 20)));
    let texts: Vec<_> = messages_of(&s.snapshot())
        .iter()
        .map(|m| m["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(texts, ["one", "two, edited"]);
    let list = json(&s.snapshot().conversations_json);
    assert!(list.iter().all(|c| c["unread"] == 0));
}

#[test]
fn history_of_another_conversation_is_dropped_and_deselect_clears() {
    let mut s = loaded_state();
    s.select("0:c1");
    s.set_history(
        0,
        &ConversationId("c2".into()),
        &[msg("c2", "z", "stale", false, 1)],
    );
    assert!(messages_of(&s.snapshot()).is_empty());
    assert_eq!(s.select("nonsense"), None);
    assert_eq!(s.select(""), None);
    let snap = s.snapshot();
    assert_eq!(
        (
            snap.current_conversation.as_str(),
            snap.current_title.as_str()
        ),
        ("", "")
    );
}

#[test]
fn history_load_keeps_messages_that_arrived_meanwhile() {
    let mut s = loaded_state();
    s.select("0:c1");
    s.apply_event(0, Event::Message(msg("c1", "m3", "live", false, 30)));
    s.set_history(
        0,
        &ConversationId("c1".into()),
        &[
            msg("c1", "m2", "two", true, 20),
            msg("c1", "m3", "live", false, 30),
        ],
    );
    let ids: Vec<_> = messages_of(&s.snapshot())
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, ["m2", "m3"]);
}

#[test]
fn clearing_a_backend_forgets_its_selection_and_unread() {
    let mut s = loaded_state();
    s.apply_event(1, Event::Message(msg("c1", "u", "x", false, 1)));
    s.select("1:c9");
    s.clear_backend(1);
    let snap = s.snapshot();
    assert_eq!(conv_ids(&snap), ["0:c1", "0:c2"]);
    assert_eq!(snap.current_conversation, "");
    assert!(snap.signed_in);
    s.clear_backend(0);
    assert!(!s.snapshot().signed_in);
}

#[test]
fn a_language_switch_translates_the_shown_error_and_notes_title() {
    let mut s = State::new(&["fake-a"], "en", "system");
    s.set_accounts(0, vec![account("a1", "Demo Alpha")]);
    let mut notes = conv("n1", "", Some(1));
    notes.kind = ConversationKind::Notes;
    s.set_conversations(0, vec![notes]);
    s.select("0:n1");
    s.set_error(ErrorKind::Network);
    assert_eq!(s.snapshot().current_title, "Notes");
    s.set_language("de");
    let snap = s.snapshot();
    assert_eq!(snap.current_title, "Notizen");
    assert_eq!(
        snap.error_text,
        "Der Dienst ist nicht erreichbar. Prüfe deine Verbindung."
    );
}

#[test]
fn another_active_account_forgets_the_old_chats_but_a_reload_does_not() {
    let mut s = loaded_state();
    s.set_connection(1, Some(ConnectionState::Connected));
    s.apply_event(1, Event::Message(msg("c1", "u", "x", false, 1)));
    s.select("1:c9");
    // The same account again (a reload) keeps everything.
    s.set_accounts(1, vec![account("b1", "Demo Beta")]);
    assert_eq!(s.snapshot().current_conversation, "1:c9");
    s.set_accounts(1, vec![account("b2", "Demo Gamma")]);
    let snap = s.snapshot();
    assert_eq!(snap.current_conversation, "");
    assert_eq!(conv_ids(&snap), ["0:c1", "0:c2"]);
    assert_eq!(snap.connection, "connected");
    assert!(s.begin_send("hello").is_none());
    s.set_conversations(1, vec![conv("c1", "Newest", Some(9_000))]);
    assert_eq!(json(&s.snapshot().conversations_json)[0]["unread"], 0);
    // Accounts of the other backend stay untouched.
    assert_eq!(json(&snap.accounts_json).len(), 2);
}

#[test]
fn connection_and_presence_events() {
    let mut s = loaded_state();
    assert_eq!(s.snapshot().connection, "offline");
    s.apply_event(0, Event::Connection(ConnectionState::Reconnecting));
    assert_eq!(s.snapshot().connection, "reconnecting");
    s.apply_event(1, Event::Connection(ConnectionState::Connected));
    assert_eq!(s.snapshot().connection, "connected");
    s.set_connection(1, None);
    s.set_connection(0, None);
    assert_eq!(s.snapshot().connection, "offline");

    assert_eq!(s.snapshot().presence, "unknown");
    // Only the own account counts.
    s.apply_event(
        0,
        Event::Presence {
            account: AccountId("someone".into()),
            presence: Presence::Away,
        },
    );
    assert_eq!(s.snapshot().presence, "unknown");
    s.apply_event(
        0,
        Event::Presence {
            account: AccountId("a1".into()),
            presence: Presence::Away,
        },
    );
    assert_eq!(s.snapshot().presence, "away");
    assert_eq!(json(&s.snapshot().accounts_json)[0]["presence"], "away");
}

#[test]
fn optimistic_message_and_echo_dedupe() {
    let mut s = loaded_state();
    assert!(s.begin_send("hi").is_none(), "nothing selected");
    s.select("0:c1");
    assert!(s.begin_send("  \n\t ").is_none());
    let job = s.begin_send("  hello  ").unwrap();
    assert_eq!((job.backend, job.text.as_str()), (0, "hello"));
    let m = messages_of(&s.snapshot());
    assert_eq!(m.len(), 1);
    assert_eq!(
        (m[0]["pending"].clone(), m[0]["fromMe"].clone()),
        (json!(true), json!(true))
    );
    assert_eq!(m[0]["sender"], "Demo Alpha");
    // The conversation moves to the top at once.
    assert_eq!(json(&s.snapshot().conversations_json)[0]["id"], "0:c1");
    s.finish_send(&job.local_id, Ok(()));
    assert_eq!(messages_of(&s.snapshot())[0]["pending"], false);
    // The echo replaces the local message.
    s.apply_event(0, Event::Message(msg("c1", "real", "hello", true, 99)));
    let m = messages_of(&s.snapshot());
    assert_eq!((m.len(), m[0]["id"].clone()), (1, json!("real")));
}

#[test]
fn echo_before_the_answer_and_failure() {
    let mut s = loaded_state();
    s.select("0:c1");
    let job = s.begin_send("hello").unwrap();
    s.apply_event(0, Event::Message(msg("c1", "real", "hello", true, 99)));
    s.finish_send(&job.local_id, Ok(()));
    assert_eq!(messages_of(&s.snapshot()).len(), 1);

    let job = s.begin_send("again").unwrap();
    s.finish_send(&job.local_id, Err(ErrorKind::Network));
    let snap = s.snapshot();
    let last = messages_of(&snap).pop().unwrap();
    assert_eq!(
        (last["failed"].clone(), last["pending"].clone()),
        (json!(true), json!(false))
    );
    assert_eq!(
        snap.error_text,
        "The service could not be reached. Check your connection."
    );
    // A failed message is not mistaken for an echo.
    s.apply_event(0, Event::Message(msg("c1", "real2", "again", true, 100)));
    assert_eq!(messages_of(&s.snapshot()).len(), 3);
}

#[test]
fn snapshot_json_has_the_fields_of_the_contract() {
    let mut s = loaded_state();
    s.select("0:c1");
    s.begin_send("x").unwrap();
    let snap = s.snapshot();
    let keys = |v: &Value| {
        let mut k: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert_eq!(
        keys(&json(&snap.accounts_json)[0]),
        ["active", "backend", "id", "kind", "name", "presence"]
    );
    assert_eq!(
        keys(&json(&snap.conversations_json)[0]),
        [
            "backend",
            "id",
            "kind",
            "lastActivityMs",
            "muted",
            "preview",
            "title",
            "unread"
        ]
    );
    assert_eq!(
        keys(&messages_of(&snap)[0]),
        [
            "failed", "fromMe", "id", "pending", "sender", "sentAtMs", "text"
        ]
    );
    let c = &json(&snap.conversations_json)[0];
    assert!(c["unread"].is_u64() && c["lastActivityMs"].is_i64() && c["muted"].is_boolean());
    assert_eq!(json(&snap.accounts_json)[0]["kind"], "personal");
    assert_eq!(c["kind"], "direct");
    // Fresh state: the contract's defaults.
    let fresh = State::new(&[], "en", "system").snapshot();
    assert_eq!(
        (
            fresh.accounts_json.as_str(),
            fresh.conversations_json.as_str(),
            fresh.messages_json.as_str()
        ),
        ("[]", "[]", "[]")
    );
    assert_eq!(
        (
            fresh.presence.as_str(),
            fresh.connection.as_str(),
            fresh.sign_in_state.as_str()
        ),
        ("unknown", "offline", "idle")
    );
    assert!(!fresh.signed_in && !fresh.busy && fresh.error_text.is_empty());
}

// ---- the hub with a fake backend ----

#[tokio::test]
async fn start_loads_everything_and_registers_the_endpoint() {
    let fake = Fake::new("fake");
    let h = start("start", &[&fake]);
    h.ready(&fake).await;
    let s = h.core.snapshot();
    assert!(s.signed_in);
    assert_eq!(s.presence, "busy");
    assert_eq!(s.sign_in_state, "idle");
    assert_eq!(conv_ids(&s), ["0:c2", "0:c1"]);
    assert!(s.error_text.is_empty());
    assert_eq!(json(&s.accounts_json)[0]["name"], "Demo Alpha");
    // Order: accounts, conversations (limit 50), events, presence.
    let calls = fake.calls();
    assert_eq!(
        calls[..4],
        ["accounts", "conversations 50", "events", "presence"]
    );
    assert!(h.changes.load(Ordering::SeqCst) > 0);
    until_ok("not busy", || !h.core.snapshot().busy).await;
}

#[tokio::test]
async fn not_signed_in_is_no_account_and_no_error() {
    let fake = Fake::signed_out("fake");
    let h = start("nosignin", &[&fake]);
    until_ok("asked", || !fake.calls().is_empty()).await;
    until_ok("idle", || !h.core.snapshot().busy).await;
    let s = h.core.snapshot();
    assert!(!s.signed_in);
    assert_eq!(s.error_text, "");
    assert_eq!(s.accounts_json, "[]");
    assert_eq!(s.connection, "offline");
    assert_eq!(fake.calls(), ["accounts"]);
}

#[tokio::test]
async fn other_start_errors_show_a_translated_text() {
    let fake = Fake::new("fake");
    *fake.accounts.lock().unwrap() = Err(ErrorKind::Network);
    let h = start("starterror", &[&fake]);
    let s = h.until("error", |s| !s.error_text.is_empty()).await;
    assert_eq!(
        s.error_text,
        "The service could not be reached. Check your connection."
    );
    assert!(!s.signed_in);
    h.send(Command::ClearError);
    h.until("cleared", |s| s.error_text.is_empty()).await;
}

#[tokio::test]
async fn no_backend_is_offline_and_idle() {
    let h = start("nobackend", &[]);
    let s = h.core.snapshot();
    assert_eq!((s.connection.as_str(), s.signed_in), ("offline", false));
    h.send(Command::BeginSignIn {
        kind: AccountKind::Work,
        browser: false,
    });
    let s = h.until("failed", |s| s.sign_in_state == "failed").await;
    assert!(!s.error_text.is_empty());
}

#[tokio::test]
async fn two_backends_merge_and_select_goes_to_the_right_one() {
    let (a, b) = (Fake::new("fake-a"), Fake::new("fake-b"));
    b.convs.lock().unwrap()[0] = conv("c1", "Same raw id", Some(9_000));
    b.history
        .lock()
        .unwrap()
        .insert("c1".into(), vec![msg("c1", "bm1", "from b", false, 5)]);
    let h = start("two", &[&a, &b]);
    until_ok("both events", || a.has_events() && b.has_events()).await;
    let s = h.until("merged", |s| conv_ids(s).len() == 4).await;
    assert_eq!(json(&s.accounts_json).len(), 2);
    assert_eq!(conv_ids(&s)[0], "1:c1");

    h.send(Command::Select("1:c1".into()));
    let s = h.until("history", |s| !messages_of(s).is_empty()).await;
    assert_eq!(messages_of(&s)[0]["text"], "from b");
    assert_eq!(s.current_title, "Same raw id");
    assert!(b.calls().contains(&"messages c1 50".to_string()));
    assert!(!a.calls().iter().any(|c| c.starts_with("messages")));

    // Presence of the first signed-in backend; connection: any connected.
    a.emit(Event::Connection(ConnectionState::Reconnecting));
    h.until("reconnecting", |s| s.connection == "reconnecting")
        .await;
    b.emit(Event::Connection(ConnectionState::Connected));
    h.until("connected", |s| s.connection == "connected").await;
}

#[tokio::test]
async fn select_loads_history_oldest_first_and_marks_read() {
    let fake = Fake::new("fake");
    let h = start("select", &[&fake]);
    h.ready(&fake).await;
    fake.emit(Event::Message(msg("c1", "m3", "new one", false, 30_000)));
    let s = h
        .until("unread", |s| {
            json(&s.conversations_json).iter().any(|c| c["unread"] == 1)
        })
        .await;
    assert_eq!(conv_ids(&s)[0], "0:c1");
    h.send(Command::Select("0:c1".into()));
    let s = h.until("history", |s| messages_of(s).len() == 2).await;
    assert_eq!(s.current_conversation, "0:c1");
    assert_eq!(s.current_title, "Demo Bravo");
    let m = messages_of(&s);
    assert_eq!(
        (m[0]["id"].clone(), m[1]["id"].clone()),
        (json!("m1"), json!("m2"))
    );
    assert_eq!(m[1]["fromMe"], true);
    assert!(json(&s.conversations_json).iter().all(|c| c["unread"] == 0));
    // Live messages of the selected conversation are appended.
    fake.emit(Event::Message(msg("c1", "m3", "live", false, 40_000)));
    let s = h.until("live", |s| messages_of(s).len() == 3).await;
    assert!(json(&s.conversations_json).iter().all(|c| c["unread"] == 0));
}

#[tokio::test]
async fn unknown_conversation_in_an_event_reloads_the_list() {
    let fake = Fake::new("fake");
    let h = start("unknownconv", &[&fake]);
    h.ready(&fake).await;
    fake.convs
        .lock()
        .unwrap()
        .push(conv("c3", "Demo Delta", Some(50_000)));
    fake.emit(Event::Message(msg("c3", "n1", "hello", false, 50_000)));
    let s = h.until("reloaded", |s| conv_ids(s).len() == 3).await;
    assert_eq!(conv_ids(&s)[0], "0:c3");
    let s = h
        .until("unread", |s| json(&s.conversations_json)[0]["unread"] == 1)
        .await;
    assert_eq!(json(&s.conversations_json)[0]["title"], "Demo Delta");
}

#[tokio::test]
async fn send_shows_pending_then_confirms_and_survives_the_echo() {
    let fake = Fake::new("fake");
    let h = start("send", &[&fake]);
    h.ready(&fake).await;
    h.send(Command::Select("0:c1".into()));
    h.until("history", |s| messages_of(s).len() == 2).await;
    h.send(Command::Send("   ".into()));
    h.send(Command::Send(String::new()));

    let (open, gate) = oneshot::channel();
    *fake.send_gate.lock().unwrap() = Some(gate);
    h.send(Command::Send("hello demo".into()));
    let s = h.core.snapshot();
    let last = messages_of(&s).pop().unwrap();
    assert_eq!(last["pending"], true, "shown at once");
    until_ok("backend asked", || {
        fake.calls().iter().any(|c| c == "send c1 hello demo")
    })
    .await;
    open.send(()).unwrap();
    let s = h
        .until("confirmed", |s| {
            messages_of(s).last().is_some_and(|m| m["pending"] == false)
        })
        .await;
    assert_eq!(messages_of(&s).len(), 3);
    assert_eq!(s.error_text, "");
    // The echo from the service does not double it.
    fake.emit(Event::Message(msg("c1", "real", "hello demo", true, 99)));
    let s = h
        .until("echo", |s| {
            messages_of(s).last().is_some_and(|m| m["id"] == "real")
        })
        .await;
    assert_eq!(messages_of(&s).len(), 3);
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.starts_with("send"))
            .count(),
        1
    );
}

#[tokio::test]
async fn failed_send_is_marked_with_a_text() {
    let fake = Fake::new("fake");
    *fake.send_result.lock().unwrap() = Some(ErrorKind::RateLimited);
    let h = start("sendfail", &[&fake]);
    h.ready(&fake).await;
    h.send(Command::Select("0:c1".into()));
    h.until("history", |s| messages_of(s).len() == 2).await;
    h.send(Command::Send("will fail".into()));
    let s = h
        .until("failed", |s| {
            messages_of(s).last().is_some_and(|m| m["failed"] == true)
        })
        .await;
    assert_eq!(messages_of(&s).last().unwrap()["pending"], false);
    assert_eq!(
        s.error_text,
        "The service is limiting requests. Please try again in a moment."
    );
}

#[tokio::test]
async fn presence_commands_reach_the_backend_and_are_read_back() {
    let fake = Fake::new("fake");
    let h = start("presence", &[&fake]);
    h.ready(&fake).await;
    h.send(Command::SetPresence(Some("dnd".into())));
    h.until("dnd", |s| s.presence == "dnd").await;
    assert!(
        fake.calls()
            .contains(&"set_presence Some(DoNotDisturb)".to_string())
    );
    h.send(Command::SetPresence(None));
    h.until("auto", |s| s.presence == "available").await;
    assert!(fake.calls().contains(&"set_presence None".to_string()));
    let before = fake.calls().len();
    h.send(Command::SetPresence(Some("sleepy".into())));
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(fake.calls().len(), before, "unknown names are ignored");
    // An event for the own account changes it too.
    fake.emit(Event::Presence {
        account: AccountId("a1".into()),
        presence: Presence::Away,
    });
    h.until("away", |s| s.presence == "away").await;
}

#[tokio::test]
async fn presence_is_read_again_after_the_connection_is_up() {
    let fake = Fake::new("fake");
    let h = start("presence-again", &[&fake]);
    h.ready(&fake).await;
    // The service shows the new endpoint as online a moment after connecting.
    *fake.presence.lock().unwrap() = Presence::Away;
    fake.emit(Event::Connection(ConnectionState::Connected));
    h.until("away", |s| s.presence == "away").await;
}

// ---- sign-in ----

fn demo_account() -> Account {
    account("a9", "Demo Gamma")
}

#[tokio::test]
async fn device_code_sign_in_waits_then_loads_the_account() {
    let fake = Fake::signed_out("fake");
    let h = start("devcode", &[&fake]);
    until_ok("started", || !fake.calls().is_empty()).await;
    let result = fake.gate_complete();
    h.send(Command::BeginSignIn {
        kind: AccountKind::Work,
        browser: false,
    });
    let s = h.until("waiting", |s| s.sign_in_state == "waiting").await;
    assert_eq!(s.sign_in_url, "https://sign-in.example/device");
    assert_eq!(s.sign_in_code, "ABCD-1234");
    assert!(!s.signed_in);
    assert!(fake.calls().contains(&"begin DeviceCode Work".to_string()));
    assert!(fake.calls().contains(&"complete None".to_string()));
    result.send(Ok(demo_account())).unwrap();
    let s = h
        .until("signed in", |s| s.signed_in && s.sign_in_state == "done")
        .await;
    assert_eq!(s.error_text, "");
    h.until("loaded", |s| conv_ids(s).len() == 2).await;
    until_ok("events", || fake.has_events()).await;
    assert_eq!(
        json(&h.core.snapshot().accounts_json)[0]["name"],
        "Demo Gamma"
    );
}

#[tokio::test]
async fn sign_in_errors_are_translated_by_kind() {
    for (kind, text) in [
        (ErrorKind::SignInDeclined, "The sign-in was declined."),
        (
            ErrorKind::SignInExpired,
            "The sign-in code has expired. Please start again.",
        ),
        (
            ErrorKind::Network,
            "The service could not be reached. Check your connection.",
        ),
        (
            ErrorKind::RateLimited,
            "The service is limiting requests. Please try again in a moment.",
        ),
        (
            ErrorKind::SessionExpired,
            "Your sign-in has expired. Please sign in again.",
        ),
        (
            ErrorKind::Service,
            "Something went wrong. Please try again.",
        ),
    ] {
        let fake = Fake::signed_out("fake");
        let h = start("signinerr", &[&fake]);
        until_ok("started", || !fake.calls().is_empty()).await;
        let result = fake.gate_complete();
        h.send(Command::BeginSignIn {
            kind: AccountKind::Personal,
            browser: false,
        });
        h.until("waiting", |s| s.sign_in_state == "waiting").await;
        result.send(Err(kind)).unwrap();
        let s = h.until("failed", |s| s.sign_in_state == "failed").await;
        assert_eq!(s.error_text, text, "{kind:?}");
        assert!(!s.signed_in && s.sign_in_code.is_empty());
        // Cancelling leaves the failure and its text.
        h.send(Command::CancelSignIn);
        let s = h.until("idle", |s| s.sign_in_state == "idle").await;
        assert_eq!(s.error_text, "");
    }
}

#[tokio::test]
async fn begin_error_fails_the_sign_in() {
    let fake = Fake::signed_out("fake");
    *fake.begin_error.lock().unwrap() = Some(ErrorKind::SignInBlocked);
    let h = start("beginerr", &[&fake]);
    h.send(Command::BeginSignIn {
        kind: AccountKind::Work,
        browser: true,
    });
    let s = h.until("failed", |s| s.sign_in_state == "failed").await;
    assert_eq!(
        s.error_text,
        "Your organisation or the service does not allow this sign-in."
    );
}

#[tokio::test]
async fn browser_sign_in_asks_for_the_address() {
    let fake = Fake::signed_out("fake");
    {
        let mut p = fake.prompt.lock().unwrap();
        p.method = SignInMethod::Browser;
        p.user_code = None;
        p.needs_response = true;
        p.url = "https://sign-in.example/start".into();
    }
    let h = start("browser", &[&fake]);
    until_ok("started", || !fake.calls().is_empty()).await;
    let result = fake.gate_complete();
    h.send(Command::BeginSignIn {
        kind: AccountKind::Personal,
        browser: true,
    });
    let s = h.until("browser", |s| s.sign_in_state == "browser").await;
    assert_eq!(
        (s.sign_in_url.as_str(), s.sign_in_code.as_str()),
        ("https://sign-in.example/start", "")
    );
    assert!(fake.calls().contains(&"begin Browser Personal".to_string()));
    // No address yet: nothing happens.
    h.send(Command::CompleteSignIn(None));
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(h.core.snapshot().sign_in_state, "browser");
    h.send(Command::CompleteSignIn(Some(
        "https://back.example/?code=demo".into(),
    )));
    until_ok("completing", || {
        fake.calls()
            .contains(&"complete Some(\"https://back.example/?code=demo\")".to_string())
    })
    .await;
    result.send(Ok(demo_account())).unwrap();
    let s = h
        .until("done", |s| s.sign_in_state == "done" && s.signed_in)
        .await;
    assert_eq!(s.sign_in_url, "");
}

#[tokio::test]
async fn a_second_address_does_not_restart_the_running_completion() {
    let fake = Fake::signed_out("fake");
    {
        let mut p = fake.prompt.lock().unwrap();
        p.method = SignInMethod::Browser;
        p.user_code = None;
        p.needs_response = true;
    }
    let h = start("browsertwice", &[&fake]);
    until_ok("started", || !fake.calls().is_empty()).await;
    let result = fake.gate_complete();
    h.send(Command::BeginSignIn {
        kind: AccountKind::Personal,
        browser: true,
    });
    h.until("browser", |s| s.sign_in_state == "browser").await;
    let address = || Command::CompleteSignIn(Some("https://back.example/?code=demo".into()));
    h.send(address());
    until_ok("completing", || {
        fake.calls().iter().any(|c| c.starts_with("complete"))
    })
    .await;
    h.send(address());
    tokio::time::sleep(Duration::from_millis(20)).await;
    result.send(Ok(demo_account())).unwrap();
    h.until("done", |s| s.sign_in_state == "done" && s.signed_in)
        .await;
    let completes = fake
        .calls()
        .iter()
        .filter(|c| c.starts_with("complete"))
        .count();
    assert_eq!(completes, 1);
}

#[tokio::test]
async fn cancel_aborts_the_waiting_sign_in() {
    let fake = Fake::signed_out("fake");
    let h = start("cancel", &[&fake]);
    until_ok("started", || !fake.calls().is_empty()).await;
    let result = fake.gate_complete();
    h.send(Command::BeginSignIn {
        kind: AccountKind::Personal,
        browser: false,
    });
    h.until("waiting", |s| s.sign_in_state == "waiting").await;
    h.send(Command::CancelSignIn);
    let s = h.until("idle", |s| s.sign_in_state == "idle").await;
    assert_eq!((s.sign_in_url.as_str(), s.sign_in_code.as_str()), ("", ""));
    // The task is gone: a late result changes nothing.
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(result.send(Ok(demo_account())).is_err());
    tokio::time::sleep(Duration::from_millis(20)).await;
    let s = h.core.snapshot();
    assert_eq!((s.sign_in_state.as_str(), s.signed_in), ("idle", false));
}

#[tokio::test]
async fn sign_out_clears_the_state() {
    let fake = Fake::new("fake");
    let h = start("signout", &[&fake]);
    h.ready(&fake).await;
    h.send(Command::Select("0:c1".into()));
    h.until("history", |s| messages_of(s).len() == 2).await;
    h.send(Command::SignOut("0:a1".into()));
    let s = h.until("signed out", |s| !s.signed_in).await;
    assert_eq!(
        (s.accounts_json.as_str(), s.conversations_json.as_str()),
        ("[]", "[]")
    );
    assert_eq!(s.current_conversation, "");
    assert_eq!(s.messages_json, "[]");
    assert_eq!(s.connection, "offline");
    assert_eq!(s.presence, "unknown");
    assert_eq!(s.error_text, "");
    assert!(fake.calls().contains(&"sign_out".to_string()));
    // A bad id does nothing.
    h.send(Command::SignOut("garbage".into()));
    h.send(Command::SignOut("7:x".into()));
}

// ---- settings and texts ----

#[tokio::test]
async fn language_and_theme_are_saved_atomically_and_revision_grows() {
    let h = start("settingsave", &[]);
    let path = h.dir.join("gui.json");
    let s = h.core.snapshot();
    assert_eq!(
        (s.language.as_str(), s.theme.as_str(), s.revision),
        ("en", "system", 0)
    );
    assert_eq!(h.core.tr("presence-dnd", None), "Do not disturb");

    h.send(Command::SetLanguage("de".into()));
    h.send(Command::SetTheme("dark".into()));
    let s = h.core.snapshot();
    assert_eq!(
        (s.language.as_str(), s.theme.as_str(), s.revision),
        ("de", "dark", 1)
    );
    assert_eq!(h.core.tr("presence-dnd", None), "Nicht stören");
    until_ok("saved", || {
        Settings::load(&path, Some("en"))
            == Settings {
                language: "de".into(),
                theme: "dark".into(),
            }
    })
    .await;
    assert!(!h.dir.join("gui.json.tmp").exists());

    // Invalid values change nothing; the same language does not bump the revision.
    h.send(Command::SetLanguage("fr".into()));
    h.send(Command::SetTheme("neon".into()));
    h.send(Command::SetLanguage("de".into()));
    let s = h.core.snapshot();
    assert_eq!(
        (s.language.as_str(), s.theme.as_str(), s.revision),
        ("de", "dark", 1)
    );
    h.send(Command::SetLanguage("en".into()));
    assert_eq!(h.core.snapshot().revision, 2);
}

#[tokio::test]
async fn settings_load_from_the_file_and_overrides_are_not_saved() {
    let dir = temp_dir("settingload");
    let path = dir.join("gui.json");
    Settings {
        language: "de".into(),
        theme: "light".into(),
    }
    .save(&path)
    .unwrap();

    let core = Core::start(
        &tokio::runtime::Handle::current(),
        Vec::new(),
        SettingsStore {
            path: Some(path.clone()),
            ..SettingsStore::default()
        },
        Arc::new(|| {}),
    );
    let s = core.snapshot();
    assert_eq!((s.language.as_str(), s.theme.as_str()), ("de", "light"));

    let core = Core::start(
        &tokio::runtime::Handle::current(),
        Vec::new(),
        SettingsStore {
            path: Some(path.clone()),
            language_override: Some("en".into()),
            theme_override: Some("dark".into()),
        },
        Arc::new(|| {}),
    );
    let s = core.snapshot();
    assert_eq!((s.language.as_str(), s.theme.as_str()), ("en", "dark"));
    assert_eq!(Settings::load(&path, None).theme, "light", "file untouched");
    // Changing one value saves it and keeps the file's other value.
    core.dispatch(Command::SetLanguage("de".into()));
    core.dispatch(Command::SetLanguage("en".into()));
    until_ok("saved", || Settings::load(&path, None).language == "en").await;
    assert_eq!(Settings::load(&path, None).theme, "light");
}

#[tokio::test]
async fn tr_uses_the_current_language_with_fallbacks_and_arguments() {
    let h = start("tr", &[]);
    assert_eq!(
        h.core.tr("error-network", None),
        "The service could not be reached. Check your connection."
    );
    assert_eq!(h.core.tr("no.such-key", None), "no.such-key");
    h.send(Command::SetLanguage("de".into()));
    assert_eq!(
        h.core.tr("error-network", None),
        "Der Dienst ist nicht erreichbar. Prüfe deine Verbindung."
    );
    assert_eq!(h.core.tr("no.such-key", Some(r#"{"n":3}"#)), "no.such-key");
    // The protocol's own texts are there too (plural with an argument).
    assert_eq!(
        h.core.tr("unread-messages", Some(r#"{"count": 1}"#)),
        "1 ungelesene Nachricht"
    );
    assert_eq!(
        h.core.tr("unread-messages", Some(r#"{"count": 2}"#)),
        "2 ungelesene Nachrichten"
    );
}

#[tokio::test]
async fn busy_is_set_while_a_request_runs() {
    let fake = Fake::new("fake");
    let h = start("busy", &[&fake]);
    h.ready(&fake).await;
    until_ok("idle", || !h.core.snapshot().busy).await;
    h.send(Command::Select("0:c1".into()));
    h.until("history", |s| messages_of(s).len() == 2).await;
    until_ok("idle again", || !h.core.snapshot().busy).await;
}

#[tokio::test]
async fn the_event_stream_ending_means_offline() {
    let fake = Fake::new("fake");
    let h = start("streamend", &[&fake]);
    h.ready(&fake).await;
    *fake.events_tx.lock().unwrap() = None;
    h.until("offline", |s| s.connection == "offline").await;
}
