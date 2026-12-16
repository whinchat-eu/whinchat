//! A backend with invented data: no network, no account. For `--demo`,
//! screenshots and tests. Names, texts and addresses are synthetic.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use whinchat_protocol::{
    Account, AccountId, AccountKind, Backend, BoxFuture, BoxStream, Capabilities, ConnectionState,
    Conversation, ConversationId, ConversationKind, DataSheet, Error, ErrorKind, Event, Message,
    MessageId, Presence, Result, SecurityInfo, SecurityPolicy, Sender, SignInMethod, SignInPrompt,
};

use super::state::now_ms;

const OTHERS: [&str; 5] = [
    "Demo Bravo",
    "Demo Charlie",
    "Demo Delta",
    "Demo Echo",
    "Demo Foxtrot",
];

const TEXTS: [&str; 24] = [
    "Morning! Did the build finish overnight?",
    "I pushed the fix, please have a look when you can.",
    "Lunch at noon? The new place around the corner opens today.",
    "Can we move the sync to 15:30?",
    "Thanks, that helps a lot.",
    "I will be offline for an hour, back soon.",
    "The draft is in the shared folder.",
    "Sounds good to me.",
    "Who takes the notes today?",
    "Reminder: the demo starts in ten minutes.",
    "Great, I will update the plan.",
    "Not sure yet, let me check and get back to you.",
    "Guten Morgen! Ist der Build über Nacht durchgelaufen?",
    "Ich habe den Fix hochgeladen, schau bitte kurz drauf.",
    "Mittagessen um zwölf? Das neue Lokal um die Ecke macht heute auf.",
    "Können wir den Termin auf 15:30 verschieben?",
    "Danke, das hilft mir sehr.",
    "Ich bin eine Stunde weg, gleich wieder da.",
    "Der Entwurf liegt im gemeinsamen Ordner.",
    "Klingt gut für mich.",
    "Wer schreibt heute das Protokoll?",
    "Erinnerung: Die Vorführung beginnt in zehn Minuten.",
    "Prima, ich passe den Plan an.",
    "Bin mir noch nicht sicher, ich prüfe das und melde mich.",
];

const NOTES: [&str; 6] = [
    "Buy oat milk and coffee beans.",
    "Ideen fürs Wochenende: Wandern, Kino, Kochen.",
    "Renew the library card before Friday.",
    "Lesestapel: noch drei Kapitel.",
    "Plant the herbs on the balcony.",
    "Fahrrad zur Inspektion bringen.",
];

/// Title, kind and whether it is muted.
const CONVERSATIONS: [(&str, ConversationKind, bool); 8] = [
    ("Notes", ConversationKind::Notes, false),
    ("Demo Bravo", ConversationKind::Direct, false),
    ("Demo Charlie", ConversationKind::Direct, false),
    ("Demo Delta", ConversationKind::Direct, false),
    ("Project Lighthouse", ConversationKind::Group, false),
    ("Wochenendplanung", ConversationKind::Group, false),
    ("General", ConversationKind::Channel, true),
    ("Release-Kanal", ConversationKind::Channel, false),
];

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Conv {
    info: Conversation,
    messages: Vec<Message>,
}

struct Data {
    signed_in: bool,
    kind: AccountKind,
    presence: Presence,
    convs: Vec<Conv>,
    counter: u64,
}

struct Shared {
    account: AccountId,
    display_name: String,
    seed: usize,
    sign_in_delay: Duration,
    event_every: Duration,
    data: Mutex<Data>,
}

pub struct DemoBackend {
    id: &'static str,
    shared: Arc<Shared>,
}

impl DemoBackend {
    /// A signed-in demo account; a new message arrives every 8 seconds.
    pub fn new(id: &'static str, display_name: &str, kind: AccountKind) -> Self {
        Self::with_timing(
            id,
            display_name,
            kind,
            Duration::from_secs(2),
            Duration::from_secs(8),
        )
    }

    /// Like [`DemoBackend::new`], with the wait of a device-code sign-in and
    /// the time between the events of the stream.
    pub fn with_timing(
        id: &'static str,
        display_name: &str,
        kind: AccountKind,
        sign_in_delay: Duration,
        event_every: Duration,
    ) -> Self {
        let seed = display_name.bytes().map(usize::from).sum::<usize>();
        let shared = Shared {
            account: AccountId(format!("{id}-account")),
            display_name: display_name.to_string(),
            seed,
            sign_in_delay,
            event_every,
            data: Mutex::new(Data {
                signed_in: true,
                kind,
                presence: Presence::Available,
                convs: make_conversations(display_name, seed),
                counter: 0,
            }),
        };
        Self {
            id,
            shared: Arc::new(shared),
        }
    }
}

fn make_conversations(me: &str, seed: usize) -> Vec<Conv> {
    let now = now_ms();
    let minute = 60_000;
    CONVERSATIONS
        .iter()
        .enumerate()
        .map(|(i, &(title, kind, muted))| {
            let id = ConversationId(if i == 0 {
                "notes".into()
            } else {
                format!("c{i}")
            });
            let count = 10 + (seed + i * 7) % 21;
            let last = now - i64::try_from(i * 47 + 5).unwrap_or(0) * minute;
            // Minutes before the latest message, growing towards the oldest.
            let gap = |j: usize| 3 + (j * 5) % 11;
            let messages: Vec<Message> = (0..count)
                .map(|j| {
                    let own = kind == ConversationKind::Notes || j % 3 == 0;
                    let name = match kind {
                        ConversationKind::Direct => OTHERS[i - 1].to_string(),
                        _ => OTHERS[(i + j + seed) % OTHERS.len()].to_string(),
                    };
                    let text = if kind == ConversationKind::Notes {
                        NOTES[(j + seed) % NOTES.len()]
                    } else {
                        TEXTS[(i * 5 + j * 3 + seed) % TEXTS.len()]
                    };
                    let back = i64::try_from((j + 1..count).map(gap).sum::<usize>()).unwrap_or(0);
                    Message {
                        id: MessageId(format!("m{i}-{j}")),
                        conversation: id.clone(),
                        sender: Sender {
                            id: None,
                            name: if own { me.to_string() } else { name },
                        },
                        text: text.to_string(),
                        sent_at_ms: Some(last - back * minute),
                        attachments: Vec::new(),
                        from_me: own,
                    }
                })
                .collect();
            let latest = messages.last();
            Conv {
                info: Conversation {
                    id,
                    title: title.to_string(),
                    kind,
                    last_activity_ms: latest.and_then(|m| m.sent_at_ms),
                    preview: latest.map(|m| m.text.clone()),
                    muted,
                    unread: 0,
                },
                messages,
            }
        })
        .collect()
}

impl Shared {
    fn account(&self, d: &Data) -> Account {
        Account {
            id: self.account.clone(),
            display_name: self.display_name.clone(),
            kind: d.kind,
            active: true,
        }
    }

    fn require_sign_in(d: &Data) -> Result<()> {
        if d.signed_in {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::NotSignedIn, "not signed in"))
        }
    }

    /// Appends a message to conversation `index`, as if someone wrote it.
    fn incoming(&self, index: usize, n: usize) -> Event {
        let mut d = lock(&self.data);
        d.counter += 1;
        let id = MessageId(format!("in{}", d.counter));
        let conv = &mut d.convs[index];
        let message = Message {
            id,
            conversation: conv.info.id.clone(),
            sender: Sender {
                id: None,
                name: OTHERS[(index + n) % OTHERS.len()].to_string(),
            },
            text: TEXTS[(self.seed + index * 7 + n * 5) % TEXTS.len()].to_string(),
            sent_at_ms: Some(now_ms()),
            attachments: Vec::new(),
            from_me: false,
        };
        conv.info.preview = Some(message.text.clone());
        conv.info.last_activity_ms = message.sent_at_ms;
        conv.messages.push(message.clone());
        Event::Message(message)
    }

    /// What happens at tick `tick` of the stream: a message, sometimes a
    /// presence change.
    fn tick_events(&self, tick: usize) -> Vec<Event> {
        let mut out = vec![self.incoming(1 + (tick * 3 + self.seed) % 7, tick)];
        if tick.is_multiple_of(3) {
            let presence = [Presence::Busy, Presence::Away, Presence::Available][tick / 3 % 3];
            lock(&self.data).presence = presence;
            out.push(Event::Presence {
                account: self.account.clone(),
                presence,
            });
        }
        out
    }
}

fn event_stream(shared: Arc<Shared>) -> BoxStream<'static, Event> {
    // Right at the start: connected, and three messages that stay unread.
    let mut queue: VecDeque<Event> =
        VecDeque::from([Event::Connection(ConnectionState::Connected)]);
    queue.extend([2, 4, 7].map(|i| shared.incoming(i, 0)));
    Box::pin(futures::stream::unfold(
        (shared, queue, 0usize),
        |(shared, mut queue, mut tick)| async move {
            loop {
                if !lock(&shared.data).signed_in {
                    return None;
                }
                if let Some(event) = queue.pop_front() {
                    return Some((event, (shared, queue, tick)));
                }
                tokio::time::sleep(shared.event_every).await;
                tick += 1;
                queue.extend(shared.tick_events(tick));
            }
        },
    ))
}

impl Backend for DemoBackend {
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
        _account: &'a AccountId,
        _conversation: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>> {
        Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "no security data")) })
    }

    fn set_security_policy<'a>(
        &'a self,
        _account: &'a AccountId,
        _policy: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn accounts(&self) -> BoxFuture<'_, Result<Vec<Account>>> {
        Box::pin(async move {
            let d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            Ok(vec![self.shared.account(&d)])
        })
    }

    fn begin_sign_in(
        &self,
        method: SignInMethod,
        kind: AccountKind,
    ) -> BoxFuture<'_, Result<SignInPrompt>> {
        Box::pin(async move {
            let mut d = lock(&self.shared.data);
            d.kind = kind;
            d.counter += 1;
            let browser = method == SignInMethod::Browser;
            Ok(SignInPrompt {
                id: d.counter,
                method,
                url: if browser {
                    "https://demo.invalid/sign-in?flow=browser".into()
                } else {
                    "https://demo.invalid/device".into()
                },
                user_code: (!browser).then(|| "DEMO-4F7K".to_string()),
                expires_in_secs: Some(900),
                needs_response: browser,
            })
        })
    }

    fn complete_sign_in<'a>(
        &'a self,
        prompt: &'a SignInPrompt,
        response: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Account>> {
        Box::pin(async move {
            if prompt.needs_response {
                if response.is_none_or(|r| r.trim().is_empty()) {
                    return Err(Error::new(ErrorKind::InvalidInput, "no address"));
                }
            } else {
                tokio::time::sleep(self.shared.sign_in_delay).await;
            }
            let mut d = lock(&self.shared.data);
            d.signed_in = true;
            Ok(self.shared.account(&d))
        })
    }

    fn sign_out<'a>(&'a self, _account: &'a AccountId) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            lock(&self.shared.data).signed_in = false;
            Ok(())
        })
    }

    fn conversations<'a>(
        &'a self,
        _account: &'a AccountId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        Box::pin(async move {
            let d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            let mut list: Vec<Conversation> = d.convs.iter().map(|c| c.info.clone()).collect();
            list.sort_by_key(|c| std::cmp::Reverse(c.last_activity_ms));
            list.truncate(limit);
            Ok(list)
        })
    }

    fn messages<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        Box::pin(async move {
            let d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            let conv = d
                .convs
                .iter()
                .find(|c| c.info.id == *conversation)
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such conversation"))?;
            let skip = conv.messages.len().saturating_sub(limit);
            Ok(conv.messages[skip..].to_vec())
        })
    }

    fn send_message<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        text: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let mut d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            if text.trim().is_empty() {
                return Err(Error::new(ErrorKind::InvalidInput, "empty message"));
            }
            d.counter += 1;
            let id = MessageId(format!("out{}", d.counter));
            let conv = d
                .convs
                .iter_mut()
                .find(|c| c.info.id == *conversation)
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such conversation"))?;
            let now = Some(now_ms());
            conv.info.preview = Some(text.to_string());
            conv.info.last_activity_ms = now;
            conv.messages.push(Message {
                id,
                conversation: conversation.clone(),
                sender: Sender {
                    id: Some(self.shared.account.clone()),
                    name: self.shared.display_name.clone(),
                },
                text: text.to_string(),
                sent_at_ms: now,
                attachments: Vec::new(),
                from_me: true,
            });
            Ok(())
        })
    }

    fn presence<'a>(&'a self, _account: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
        Box::pin(async move {
            let d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            Ok(d.presence)
        })
    }

    fn set_presence<'a>(
        &'a self,
        _account: &'a AccountId,
        presence: Option<Presence>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let mut d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            // Automatic means available while the app is in use.
            d.presence = presence.unwrap_or(Presence::Available);
            Ok(())
        })
    }

    fn events<'a>(
        &'a self,
        _account: &'a AccountId,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Event>>> {
        Box::pin(async move {
            Shared::require_sign_in(&lock(&self.shared.data))?;
            Ok(event_stream(self.shared.clone()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    fn demo() -> DemoBackend {
        DemoBackend::with_timing(
            "demo-a",
            "Demo Alpha",
            AccountKind::Work,
            Duration::ZERO,
            Duration::from_millis(5),
        )
    }

    fn acct() -> AccountId {
        AccountId("demo-a-account".into())
    }

    #[tokio::test]
    async fn has_an_account_and_eight_conversations_of_all_kinds() {
        let b = demo();
        let accounts = b.accounts().await.unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].display_name, "Demo Alpha");
        assert_eq!(accounts[0].kind, AccountKind::Work);
        let list = b.conversations(&acct(), 50).await.unwrap();
        assert_eq!(list.len(), 8);
        for kind in [
            ConversationKind::Direct,
            ConversationKind::Group,
            ConversationKind::Channel,
            ConversationKind::Notes,
        ] {
            assert!(list.iter().any(|c| c.kind == kind), "{kind:?}");
        }
        assert!(
            list.windows(2)
                .all(|w| w[0].last_activity_ms >= w[1].last_activity_ms)
        );
        assert_eq!(b.conversations(&acct(), 3).await.unwrap().len(), 3);
    }

    #[tokio::test]
    async fn every_conversation_has_10_to_30_messages_oldest_first() {
        let b = demo();
        for c in b.conversations(&acct(), 50).await.unwrap() {
            let all = b.messages(&acct(), &c.id, 100).await.unwrap();
            assert!((10..=30).contains(&all.len()), "{}", c.title);
            assert!(all.windows(2).all(|w| w[0].sent_at_ms <= w[1].sent_at_ms));
            assert_eq!(b.messages(&acct(), &c.id, 5).await.unwrap().len(), 5);
        }
        let missing = ConversationId("nope".into());
        assert_eq!(
            b.messages(&acct(), &missing, 5).await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
    }

    #[tokio::test]
    async fn send_appends_and_rejects_empty_text() {
        let b = demo();
        let c = b.conversations(&acct(), 1).await.unwrap().remove(0).id;
        let before = b.messages(&acct(), &c, 100).await.unwrap().len();
        b.send_message(&acct(), &c, "Hello demo").await.unwrap();
        let after = b.messages(&acct(), &c, 100).await.unwrap();
        assert_eq!(after.len(), before + 1);
        let last = after.last().unwrap();
        assert!(last.from_me && last.text == "Hello demo");
        assert_eq!(
            b.send_message(&acct(), &c, "  ").await.unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }

    #[tokio::test]
    async fn events_start_with_connection_and_unread_then_keep_coming() {
        let b = demo();
        let mut s = b.events(&acct()).await.unwrap();
        assert_eq!(
            s.next().await,
            Some(Event::Connection(ConnectionState::Connected))
        );
        for _ in 0..3 {
            assert!(matches!(s.next().await, Some(Event::Message(m)) if !m.from_me));
        }
        // Later ticks: messages, and a presence change on every third tick.
        let mut presence = 0;
        for _ in 0..8 {
            if let Some(Event::Presence { .. }) = s.next().await {
                presence += 1;
            }
        }
        assert!(presence >= 1);
    }

    #[tokio::test]
    async fn presence_can_be_set() {
        let b = demo();
        b.set_presence(&acct(), Some(Presence::DoNotDisturb))
            .await
            .unwrap();
        assert_eq!(b.presence(&acct()).await.unwrap(), Presence::DoNotDisturb);
        b.set_presence(&acct(), None).await.unwrap();
        assert_eq!(b.presence(&acct()).await.unwrap(), Presence::Available);
    }

    #[tokio::test]
    async fn sign_out_and_in_again_with_the_fantasy_code() {
        let b = demo();
        b.sign_out(&acct()).await.unwrap();
        assert!(b.accounts().await.unwrap_err().needs_sign_in());
        assert!(b.events(&acct()).await.is_err());
        let p = b
            .begin_sign_in(SignInMethod::DeviceCode, AccountKind::Personal)
            .await
            .unwrap();
        assert_eq!(p.user_code.as_deref(), Some("DEMO-4F7K"));
        assert!(p.url.ends_with(".invalid/device"));
        let account = b.complete_sign_in(&p, None).await.unwrap();
        assert_eq!(account.kind, AccountKind::Personal);
        assert_eq!(b.accounts().await.unwrap().len(), 1);

        let p = b
            .begin_sign_in(SignInMethod::Browser, AccountKind::Work)
            .await
            .unwrap();
        assert!(p.needs_response && p.user_code.is_none());
        assert_eq!(
            b.complete_sign_in(&p, Some(" ")).await.unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        b.complete_sign_in(&p, Some("https://demo.invalid/back?x=1"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn two_demo_backends_have_their_own_data() {
        let a = demo();
        let b = DemoBackend::new("demo-b", "Demo Beta", AccountKind::Personal);
        assert_ne!(a.id(), b.id());
        let (ca, cb) = (
            a.conversations(&acct(), 50).await.unwrap(),
            b.conversations(&acct(), 50).await.unwrap(),
        );
        assert_eq!(ca.len(), cb.len());
        assert_eq!(b.accounts().await.unwrap()[0].display_name, "Demo Beta");
    }
}
