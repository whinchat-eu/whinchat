//! A backend with invented data: no network, no account. For `--demo`,
//! screenshots and tests. Names, texts and addresses are synthetic.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    Account, AccountId, AccountKind, Backend, BackendFactory, BoxFuture, BoxStream, Capabilities,
    ConnectionState, Conversation, ConversationId, ConversationKind, DataCategory, DataFlow,
    DataSheet, EndToEndInfo, Error, ErrorKind, Event, Message, MessageId, Presence, Result,
    SecurityInfo, SecurityPolicy, Sender, SignInMethod, SignInPrompt, TrafficRecord, TransportInfo,
    Verification,
};

use super::state::now_ms;
use super::store::{AccountMeta, Area, StoreData};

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

/// Titles of the group and channel conversations of the private and the club
/// account, by index in [`CONVERSATIONS`]; the work account uses the originals.
const OTHER_TITLES: [[(usize, &str); 3]; 2] = [
    [(4, "Familie"), (5, "Urlaub 2027"), (7, "Neighbours")],
    [(4, "Vorstand"), (5, "Training"), (7, "Announcements")],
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

/// How well a demo account's connection is protected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoLevel {
    /// No TLS.
    Unprotected,
    /// TLS 1.3, classical key exchange, no end-to-end encryption.
    Encrypted,
    /// Post-quantum TLS and post-quantum end-to-end encryption; a third of
    /// the conversations only use classical end-to-end encryption.
    Quantum,
}

/// What a demo account looks like.
#[derive(Clone, Debug)]
pub struct DemoSpec {
    pub profile: &'static str,
    pub name: &'static str,
    pub kind: AccountKind,
    pub level: DemoLevel,
    pub calendar_and_calls: bool,
    pub label: &'static str,
    pub color: &'static str,
    pub abbr: &'static str,
    /// The area of the seeded store: `work`, `private`.
    pub area: &'static str,
}

/// The three demo accounts.
pub const SPECS: [DemoSpec; 3] = [
    DemoSpec {
        profile: "demo-alpha",
        name: "Demo Alpha",
        kind: AccountKind::Work,
        level: DemoLevel::Quantum,
        calendar_and_calls: true,
        label: "Demo Work",
        color: "#2563eb",
        abbr: "DA",
        area: "area-work",
    },
    DemoSpec {
        profile: "demo-beta",
        name: "Demo Beta",
        kind: AccountKind::Personal,
        level: DemoLevel::Encrypted,
        calendar_and_calls: true,
        label: "Demo Private",
        color: "#16a34a",
        abbr: "DB",
        area: "area-private",
    },
    DemoSpec {
        profile: "demo-gamma",
        name: "Demo Gamma",
        kind: AccountKind::Personal,
        level: DemoLevel::Unprotected,
        calendar_and_calls: false,
        label: "Demo Club",
        color: "#d97706",
        abbr: "DG",
        area: "area-private",
    },
];

/// The names of accounts that are added in a demo run.
const NEW_NAMES: [&str; 3] = ["Demo Delta", "Demo Echo", "Demo Foxtrot"];

struct Data {
    signed_in: bool,
    kind: AccountKind,
    presence: Presence,
    convs: Vec<Conv>,
    counter: u64,
    policy: SecurityPolicy,
}

struct Shared {
    account: AccountId,
    display_name: String,
    seed: usize,
    level: DemoLevel,
    calendar_and_calls: bool,
    host: String,
    sign_in_delay: Duration,
    event_every: Duration,
    data: Mutex<Data>,
}

pub struct DemoBackend {
    shared: Arc<Shared>,
}

impl DemoBackend {
    /// A demo account; a new message arrives every 8 seconds.
    pub fn new(spec: &DemoSpec, profile: &str, signed_in: bool) -> Self {
        Self::with_timing(
            spec,
            profile,
            signed_in,
            Duration::from_secs(2),
            Duration::from_secs(8),
        )
    }

    /// Like [`DemoBackend::new`], with the wait of a device-code sign-in and
    /// the time between the events of the stream.
    pub fn with_timing(
        spec: &DemoSpec,
        profile: &str,
        signed_in: bool,
        sign_in_delay: Duration,
        event_every: Duration,
    ) -> Self {
        let seed = spec.name.bytes().map(usize::from).sum::<usize>();
        let shared = Shared {
            account: AccountId(format!("{profile}-account")),
            display_name: spec.name.to_string(),
            seed,
            level: spec.level,
            calendar_and_calls: spec.calendar_and_calls,
            host: format!("{profile}.example.invalid"),
            sign_in_delay,
            event_every,
            data: Mutex::new(Data {
                signed_in,
                kind: spec.kind,
                presence: Presence::Available,
                convs: make_conversations(spec.name, seed, spec.level),
                counter: 0,
                policy: SecurityPolicy::default(),
            }),
        };
        Self {
            shared: Arc::new(shared),
        }
    }
}

/// Makes the demo accounts: three profiles, signed in. A profile that is not
/// one of them is a new account that has to sign in first.
pub struct DemoFactory;

impl DemoFactory {
    /// Areas and account choices for a run without files.
    pub fn seed() -> StoreData {
        let area = |id: &str, name: &str| Area {
            id: id.into(),
            name: name.into(),
        };
        StoreData {
            areas: vec![area("area-work", "Work"), area("area-private", "Private")],
            accounts: SPECS
                .iter()
                .map(|s| {
                    let mut m = AccountMeta::new("demo", s.profile);
                    m.label = s.label.into();
                    m.color = s.color.into();
                    m.abbr = s.abbr.into();
                    m.area = Some(s.area.into());
                    // The third demo account runs on a connection without TLS.
                    m.allow_unprotected = s.level == DemoLevel::Unprotected;
                    m
                })
                .collect(),
        }
    }
}

impl BackendFactory for DemoFactory {
    fn id(&self) -> &'static str {
        "demo"
    }

    fn create(&self, profile: &str) -> Result<Arc<dyn Backend>> {
        let backend = if let Some(spec) = SPECS.iter().find(|s| s.profile == profile) {
            DemoBackend::new(spec, profile, true)
        } else {
            let n = profile.bytes().map(usize::from).sum::<usize>();
            let spec = DemoSpec {
                profile: "demo-new",
                name: NEW_NAMES[n % NEW_NAMES.len()],
                kind: AccountKind::Personal,
                level: DemoLevel::Encrypted,
                calendar_and_calls: true,
                label: "",
                color: "",
                abbr: "",
                area: "",
            };
            DemoBackend::new(&spec, profile, false)
        };
        Ok(Arc::new(backend))
    }

    fn profiles(&self) -> Vec<String> {
        SPECS.iter().map(|s| s.profile.to_string()).collect()
    }
}

fn make_conversations(me: &str, seed: usize, level: DemoLevel) -> Vec<Conv> {
    let now = now_ms();
    let minute = 60_000;
    CONVERSATIONS
        .iter()
        .enumerate()
        .map(|(i, &(title, kind, muted))| {
            let title = match level {
                DemoLevel::Quantum => title,
                DemoLevel::Encrypted => OTHER_TITLES[0]
                    .iter()
                    .find(|t| t.0 == i)
                    .map_or(title, |t| t.1),
                DemoLevel::Unprotected => OTHER_TITLES[1]
                    .iter()
                    .find(|t| t.0 == i)
                    .map_or(title, |t| t.1),
            };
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
                        ..Default::default()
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
                    unread: [0, 0, 2, 0, 0, 1, 0, 0][i % 8],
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

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            calendar: self.calendar_and_calls,
            calls: self.calendar_and_calls,
            reactions: true,
            attachments: true,
            read_receipts: true,
            typing_indicator: true,
            presence: true,
            link_previews: true,
            ..Capabilities::default()
        }
    }

    fn secure(&self) -> bool {
        self.level != DemoLevel::Unprotected
    }

    fn post_quantum(&self) -> bool {
        self.level == DemoLevel::Quantum
    }

    /// What the policy says about this account's connection.
    fn check_policy(&self, d: &Data) -> Result<()> {
        if (!self.secure() && !d.policy.allow_unprotected)
            || (d.policy.require_quantum_safe && !self.post_quantum())
        {
            return Err(Error::new(
                ErrorKind::InsecureConnection,
                "the connection does not meet the security policy",
            ));
        }
        Ok(())
    }

    fn security_info(&self, conversation: Option<&ConversationId>) -> SecurityInfo {
        let transport = TransportInfo {
            secure: self.secure(),
            tls_version: self.secure().then(|| "TLS 1.3".to_string()),
            key_exchange: self.secure().then(|| {
                if self.post_quantum() {
                    "X25519MLKEM768".to_string()
                } else {
                    "X25519".to_string()
                }
            }),
            post_quantum: self.post_quantum(),
            host: self.host.clone(),
        };
        let end_to_end = match self.level {
            DemoLevel::Quantum => {
                // A third of the conversations use the classical method.
                let classical = conversation
                    .is_some_and(|c| c.0.bytes().map(usize::from).sum::<usize>() % 3 == 0);
                EndToEndInfo {
                    enabled: true,
                    method: Some(if classical { "Olm" } else { "MLS-PQ" }.to_string()),
                    post_quantum: !classical,
                    verification: if classical {
                        Verification::Unverified
                    } else {
                        Verification::Verified
                    },
                }
            }
            _ => EndToEndInfo {
                enabled: false,
                method: None,
                post_quantum: false,
                verification: Verification::NotApplicable,
            },
        };
        SecurityInfo {
            transport,
            end_to_end,
        }
    }

    fn data_sheet(&self) -> DataSheet {
        let flow = |feat: &str,
                    hosts: &[&str],
                    categories: &[DataCategory],
                    third: bool,
                    optional: bool| {
            DataFlow {
                feature: feat.to_string(),
                hosts: hosts.iter().map(ToString::to_string).collect(),
                categories: categories.to_vec(),
                third_party: third,
                optional,
            }
        };
        let own = self.host.as_str();
        let mut flows = vec![
            flow(
                "messages",
                &[own],
                &[
                    DataCategory::Account,
                    DataCategory::Messages,
                    DataCategory::Contacts,
                ],
                false,
                false,
            ),
            flow(
                feature::PRESENCE,
                &[own],
                &[DataCategory::Presence],
                false,
                true,
            ),
            flow(
                feature::READ_RECEIPTS,
                &[own],
                &[DataCategory::Presence],
                false,
                true,
            ),
            flow(
                feature::TYPING,
                &[own],
                &[DataCategory::Presence],
                false,
                true,
            ),
            flow(
                feature::LINK_PREVIEWS,
                &["preview.example.invalid"],
                &[DataCategory::Metadata],
                true,
                true,
            ),
            flow(
                feature::GIFS,
                &["*.gifs.example.invalid"],
                &[DataCategory::Files, DataCategory::Metadata],
                true,
                true,
            ),
        ];
        if self.calendar_and_calls {
            flows.push(flow(
                "calendar",
                &[own],
                &[DataCategory::Calendar],
                false,
                false,
            ));
        }
        DataSheet {
            backend: "demo".into(),
            flows,
        }
    }

    fn traffic(&self, feat: &str, out: u64, inn: u64) -> Event {
        Event::Traffic(TrafficRecord {
            time_ms: now_ms(),
            host: self.host.clone(),
            feature: feat.to_string(),
            category: DataCategory::Messages,
            bytes_out: out,
            bytes_in: inn,
        })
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
            ..Default::default()
        };
        conv.info.preview = Some(message.text.clone());
        conv.info.last_activity_ms = message.sent_at_ms;
        conv.info.unread += 1;
        conv.messages.push(message.clone());
        Event::Message(message)
    }

    /// What happens at tick `tick` of the stream: a message, sometimes a
    /// presence change.
    fn tick_events(&self, tick: usize) -> Vec<Event> {
        let mut out = vec![
            self.incoming(1 + (tick * 3 + self.seed) % 7, tick),
            self.traffic("messages", 380 + 17 * tick as u64, 1200 + 90 * tick as u64),
        ];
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
    let mut queue: VecDeque<Event> = VecDeque::from([
        Event::Connection(ConnectionState::Connected),
        shared.traffic("messages", 512, 2048),
        shared.traffic(feature::PRESENCE, 96, 128),
    ]);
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
        "demo"
    }

    fn capabilities(&self) -> Capabilities {
        self.shared.capabilities()
    }

    fn data_sheet(&self) -> DataSheet {
        self.shared.data_sheet()
    }

    fn security<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: Option<&'a ConversationId>,
    ) -> BoxFuture<'a, Result<SecurityInfo>> {
        Box::pin(async move {
            let d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            self.shared.check_policy(&d)?;
            Ok(self.shared.security_info(conversation))
        })
    }

    fn set_security_policy<'a>(
        &'a self,
        _account: &'a AccountId,
        policy: &'a SecurityPolicy,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            lock(&self.shared.data).policy = *policy;
            Ok(())
        })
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
            self.shared.check_policy(&d)?;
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
                ..Default::default()
            });
            Ok(())
        })
    }

    fn mark_read<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let mut d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            if let Some(c) = d.convs.iter_mut().find(|c| c.info.id == *conversation) {
                c.info.unread = 0;
            }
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
            {
                let d = lock(&self.shared.data);
                Shared::require_sign_in(&d)?;
                self.shared.check_policy(&d)?;
            }
            Ok(event_stream(self.shared.clone()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    fn demo_of(spec: &DemoSpec) -> DemoBackend {
        DemoBackend::with_timing(
            spec,
            spec.profile,
            true,
            Duration::ZERO,
            Duration::from_millis(5),
        )
    }

    fn demo() -> DemoBackend {
        demo_of(&SPECS[0])
    }

    fn acct() -> AccountId {
        AccountId("demo-alpha-account".into())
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
        assert!(list.iter().any(|c| c.unread > 0));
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
    async fn events_start_with_connection_traffic_and_unread_then_keep_coming() {
        let b = demo();
        let mut s = b.events(&acct()).await.unwrap();
        assert_eq!(
            s.next().await,
            Some(Event::Connection(ConnectionState::Connected))
        );
        assert!(matches!(s.next().await, Some(Event::Traffic(_))));
        assert!(matches!(s.next().await, Some(Event::Traffic(_))));
        for _ in 0..3 {
            assert!(matches!(s.next().await, Some(Event::Message(m)) if !m.from_me));
        }
        // Later ticks: messages, traffic, and a presence change every third tick.
        let mut presence = 0;
        for _ in 0..12 {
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
    async fn the_factory_makes_three_signed_in_accounts_and_new_signed_out_ones() {
        let f = DemoFactory;
        assert_eq!(f.profiles().len(), 3);
        let mut ids = Vec::new();
        for p in f.profiles() {
            let b = f.create(&p).unwrap();
            assert_eq!(b.id(), "demo");
            ids.push(b.accounts().await.unwrap().remove(0).id);
        }
        ids.dedup();
        assert_eq!(ids.len(), 3);
        let fresh = f.create("acct-0123").unwrap();
        assert!(fresh.accounts().await.unwrap_err().needs_sign_in());
        // The calendar and calls are missing on the third account only.
        let caps: Vec<_> = f
            .profiles()
            .iter()
            .map(|p| f.create(p).unwrap().capabilities())
            .collect();
        assert!(caps[0].calendar && caps[1].calls && !caps[2].calendar && !caps[2].calls);
    }

    #[tokio::test]
    async fn the_three_accounts_differ_in_protection() {
        use whinchat_protocol::ProtectionLevel::{Encrypted, QuantumSafe, Unprotected};
        let f = DemoFactory;
        let mut levels = Vec::new();
        for p in f.profiles() {
            let b = f.create(&p).unwrap();
            let a = b.accounts().await.unwrap().remove(0).id;
            // The third account is unprotected: allowed in the seed, refused by default.
            b.set_security_policy(
                &a,
                &SecurityPolicy {
                    allow_unprotected: true,
                    require_quantum_safe: false,
                },
            )
            .await
            .unwrap();
            levels.push(b.security(&a, None).await.unwrap().level());
        }
        assert_eq!(levels, [QuantumSafe, Encrypted, Unprotected]);
    }

    #[tokio::test]
    async fn the_policy_refuses_unprotected_and_non_quantum_connections() {
        let c = DemoFactory.create("demo-gamma").unwrap();
        let a = AccountId("demo-gamma-account".into());
        let err = c.conversations(&a, 5).await.unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InsecureConnection);
        assert_eq!(
            c.security(&a, None).await.unwrap_err().kind(),
            ErrorKind::InsecureConnection
        );
        let allow = SecurityPolicy {
            allow_unprotected: true,
            require_quantum_safe: false,
        };
        c.set_security_policy(&a, &allow).await.unwrap();
        assert!(c.conversations(&a, 5).await.is_ok());
        let strict = SecurityPolicy {
            require_quantum_safe: true,
            ..allow
        };
        c.set_security_policy(&a, &strict).await.unwrap();
        assert_eq!(
            c.events(&a).await.err().unwrap().kind(),
            ErrorKind::InsecureConnection
        );
    }

    #[tokio::test]
    async fn the_data_sheet_lists_every_host_the_backend_uses() {
        let b = demo();
        let sheet = b.data_sheet();
        assert!(sheet.lists("demo-alpha.example.invalid"));
        assert!(sheet.lists("x.gifs.example.invalid"));
        assert!(!sheet.lists("other.invalid"));
        assert!(sheet.flows.iter().any(|f| f.optional && f.third_party));
        let no_calendar = DemoFactory.create("demo-gamma").unwrap().data_sheet();
        assert!(!no_calendar.flows.iter().any(|f| f.feature == "calendar"));
    }

    #[tokio::test]
    async fn mark_read_zeroes_the_unread_count() {
        let b = demo();
        let unread = b
            .conversations(&acct(), 50)
            .await
            .unwrap()
            .into_iter()
            .find(|c| c.unread > 0)
            .unwrap();
        b.mark_read(&acct(), &unread.id).await.unwrap();
        let after = b.conversations(&acct(), 50).await.unwrap();
        assert_eq!(after.iter().find(|c| c.id == unread.id).unwrap().unread, 0);
    }
}
