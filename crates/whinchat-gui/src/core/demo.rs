//! A backend with invented data: no network, no account. For `--demo`,
//! screenshots and tests. Names, texts and addresses are synthetic.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    Account, AccountId, AccountKind, Attachment, AttachmentChunk, AttachmentId, AttachmentSource,
    AttachmentUpload, Backend, BackendFactory, BoxFuture, BoxStream, Capabilities, ConnectionState,
    Conversation, ConversationId, ConversationKind, DataCategory, DataFlow, DataSheet,
    EndToEndInfo, Error, ErrorKind, Event, Mention, Message, MessageId, OutgoingMessage, Person,
    Presence, PrivacySettings, Reaction, ReactionAction, ReplyRef, Result, SecurityInfo,
    SecurityPolicy, Sender, SignInMethod, SignInPrompt, TrafficRecord, TransportInfo, Verification,
};

mod calendar;
mod calls;
mod convo;
mod files;
pub mod scale;

pub use self::calls::{audio_only_demo, script_incoming_call};
use self::convo::{seed_poll, seed_thread, seeded_pins};
use super::state::now_ms;
use super::store::{AccountMeta, Area, StoreData};

/// The largest file a demo account takes, 25 MiB.
const DEMO_MAX_ATTACHMENT: u64 = 25 * 1024 * 1024;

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
    /// The pinned messages, oldest pin first (`demo/convo.rs`).
    pins: Vec<MessageId>,
}

/// How well a demo account's connection is protected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoLevel {
    /// No TLS.
    Unprotected,
    /// TLS 1.3, classical key exchange, no end-to-end encryption.
    Encrypted,
    /// Post-quantum TLS and end-to-end encryption as Matrix has it (Megolm/Olm,
    /// not post-quantum: no real backend negotiates more); a third of the
    /// conversations are not verified.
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
    /// Events caused by the person's own actions (a poll sent, a vote), told by the stream.
    outbox: Vec<Event>,
    /// The calls the scripted peer plays along with (`demo/calls.rs`).
    calls: calls::Calls,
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
    /// The appointments of the account (the work account has its own).
    calendar: calendar::DemoCalendar,
    /// The person's switches: what is off is hidden and refused, as with a real service.
    privacy: Mutex<PrivacySettings>,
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
            privacy: Mutex::new(PrivacySettings::default()),
            data: Mutex::new(Data {
                signed_in,
                kind: spec.kind,
                presence: Presence::Available,
                convs: make_conversations(spec.name, seed, spec.level),
                counter: 0,
                policy: SecurityPolicy::default(),
                outbox: Vec::new(),
                calls: calls::Calls::with_ring(calls::scripted_ring(
                    spec.profile == SPECS[0].profile,
                )),
            }),
            calendar: calendar::DemoCalendar::new(spec.kind == AccountKind::Work),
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
        if let Some(scale) = scale::from_env() {
            return scale::seed(scale);
        }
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
        if let Some(b) = scale::from_env().and_then(|s| scale::backend(s, profile)) {
            return Ok(b);
        }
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
        if let Some(scale) = scale::from_env() {
            return scale::profiles(scale);
        }
        SPECS.iter().map(|s| s.profile.to_string()).collect()
    }
}

/// The text and mentions the demo shows for something sent: a formatted message keeps its
/// formatting (as source text, which the interface renders), so the demo shows what the
/// service would show; a plain one is its text.
fn shown(message: &OutgoingMessage) -> (String, Vec<Mention>) {
    let Some(doc) = &message.format else {
        return (message.text.clone(), message.mentions.clone());
    };
    let source = doc.to_source();
    // The mentions move with their words: each is found again, in order.
    let chars: Vec<char> = message.text.chars().collect();
    let mut from = 0;
    let mut mentions = Vec::new();
    for m in &message.mentions {
        let Some(words) = chars.get(m.start..m.start + m.len) else {
            continue;
        };
        let words: String = words.iter().collect();
        let rest: String = source.chars().skip(from).collect();
        if let Some(at) = rest.find(&words) {
            let start = from + rest[..at].chars().count();
            mentions.push(Mention {
                start,
                len: m.len,
                account_or_user_id: m.account_or_user_id.clone(),
            });
            from = start + m.len;
        }
    }
    (source, mentions)
}

/// Gives a few messages of the second and the fifth conversation what the
/// message functions show: formatting, a quote, reactions, files, an edited
/// and a deleted message.
fn decorate(messages: &mut [Message], index: usize) {
    if messages.len() < 10 {
        return;
    }
    let file = |id: &str| {
        let b = files::blob(id).expect("a known demo file");
        Attachment {
            id: AttachmentId(id.to_string()),
            name: b.name.to_string(),
            mime: b.mime.to_string(),
            size: Some(b.size),
            kind: b.kind,
            thumbnail_available: b.image,
        }
    };
    let reaction = |emoji: &str, count: u32, mine: bool| Reaction {
        emoji: emoji.to_string(),
        count,
        mine,
    };
    match index {
        1 => {
            messages[2].text = "**Heads up:** the *release notes* are in `docs/notes.md`, \
                see [the project page](https://example.invalid/project)."
                .to_string();
            messages[3].reactions = vec![
                reaction("\u{1F44D}", 2, true),
                reaction("\u{2764}\u{FE0F}", 1, false),
            ];
            let quoted = messages[2].clone();
            messages[4].reply_to = Some(ReplyRef {
                id: quoted.id,
                sender_name: Some(quoted.sender.name),
                preview: Some("Heads up: the release notes are in docs/notes.md".to_string()),
            });
            messages[5].attachment_info = vec![file("demo-picture")];
            messages[5].attachments = vec!["harbour-sketch.png".to_string()];
            messages[5].text = "The sketch for tomorrow.".to_string();
            messages[6].attachment_info = vec![file("demo-notes"), file("demo-archive")];
            messages[6].attachments = vec![
                "meeting-notes.txt".to_string(),
                "build-logs.zip".to_string(),
            ];
            messages[6].text = "Notes and the logs of the last run.".to_string();
            messages[9].attachment_info = vec![file("demo-voice")];
            messages[9].attachments = vec!["voice-message.ogg".to_string()];
            messages[9].text = String::new();
            messages[7].text = "This line was changed after it was sent.".to_string();
            messages[7].edited = true;
            messages[8].text = String::new();
            messages[8].deleted = true;
            // Someone names the account: the "@ me" view has something to show.
            if !messages[9].from_me {
                messages[9].text = "Could you look at the release notes before noon?".to_string();
                messages[9].mentions_me = true;
            }
            messages[1].text = "# Plan for Friday\n\
                - **Build** the release, ~~skip~~ *check* the notes\n\
                - <u>Underlined</u> and {color:green}green{/color} on the first two accounts only\n\
                > A quote from the notes\n\
                1. Tag it\n2. Announce it"
                .to_string();
        }
        4 => {
            messages[3].text = "@Demo Bravo can you take the notes today?".to_string();
            messages[3].mentions = vec![Mention {
                start: 0,
                len: 11,
                account_or_user_id: AccountId("demo-bravo".to_string()),
            }];
            messages[4].reactions = vec![
                reaction("\u{1F44D}", 3, false),
                reaction("\u{1F606}", 1, true),
                reaction("\u{1F62E}", 1, false),
            ];
        }
        _ => {}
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
            let mut messages = messages;
            decorate(&mut messages, i);
            if i == 4 {
                seed_thread(&mut messages);
            }
            if i == 2 {
                seed_poll(&mut messages);
            }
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
                pins: seeded_pins(&messages, i),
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

    /// The account has no calendar (the third demo account).
    fn require_calendar(&self) -> Result<()> {
        if !self.calendar_and_calls {
            Err(Error::new(ErrorKind::Unsupported, "no calendar"))
        } else if self.on(feature::CALENDAR) {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::PermissionDenied, "calendar off"))
        }
    }

    fn on(&self, key: &str) -> bool {
        lock(&self.privacy).feature_enabled(key)
    }

    fn capabilities(&self) -> Capabilities {
        let calendar = self.calendar_and_calls && self.on(feature::CALENDAR);
        Capabilities {
            calendar,
            calendar_read: calendar,
            calendar_write: calendar,
            calls: self.calendar_and_calls,
            call_audio: true,
            call_video: !audio_only_demo(),
            call_screen_share: !audio_only_demo(),
            call_group: true,
            call_reoffer: true,
            call_security: self.call_security(),
            reactions: true,
            attachments: true,
            replies: true,
            mentions: true,
            pins: true,
            threads: true,
            polls: true,
            people_search: true,
            // The unprotected demo account cannot change what it sent, so the
            // interface shows how it hides those functions.
            edit_messages: self.level != DemoLevel::Unprotected,
            delete_messages: self.level != DemoLevel::Unprotected,
            max_attachment_bytes: DEMO_MAX_ATTACHMENT,
            read_receipts: true,
            // Like every real backend: typing is only received, so there is no switch for it.
            typing_indicator: false,
            presence: self.on(feature::PRESENCE),
            link_previews: self.on(feature::LINK_PREVIEWS),
            // The unprotected demo account keeps both on this side only, to show the
            // interface's "only on this computer" notes.
            mute_chats: self.level != DemoLevel::Unprotected,
            mark_unread: self.level != DemoLevel::Unprotected,
            // A recording is sent as a voice message; the demo plays and hears nothing real.
            voice_messages: true,
            conversation_paging: true,
            conversation_search: true,
            rich_text: match self.level {
                DemoLevel::Quantum => whinchat_protocol::RichText::all(),
                // Like a chat service with a small set: marks, code and links only.
                DemoLevel::Encrypted => whinchat_protocol::RichText {
                    bold: true,
                    italic: true,
                    code: true,
                    links: true,
                    ..whinchat_protocol::RichText::default()
                },
                // No formatting at all: everything is sent as plain text.
                DemoLevel::Unprotected => whinchat_protocol::RichText::default(),
            },
            ..Capabilities::default()
        }
    }

    fn find<'d>(
        d: &'d mut Data,
        conversation: &ConversationId,
        message: &MessageId,
    ) -> Result<&'d mut Message> {
        d.convs
            .iter_mut()
            .find(|c| c.info.id == *conversation)
            .and_then(|c| c.messages.iter_mut().find(|m| m.id == *message))
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such message"))
    }

    /// Appends an own message; `fill` sets what makes it different from an
    /// empty one and sees the messages already there.
    fn push_own(
        &self,
        conversation: &ConversationId,
        fill: impl FnOnce(&mut Message, &[Message]),
    ) -> Result<()> {
        let mut d = lock(&self.data);
        Self::require_sign_in(&d)?;
        d.counter += 1;
        let id = MessageId(format!("out{}", d.counter));
        let conv = d
            .convs
            .iter_mut()
            .find(|c| c.info.id == *conversation)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such conversation"))?;
        let now = Some(now_ms());
        let mut m = Message {
            id,
            conversation: conversation.clone(),
            sender: Sender {
                id: Some(self.account.clone()),
                name: self.display_name.clone(),
            },
            sent_at_ms: now,
            from_me: true,
            ..Default::default()
        };
        fill(&mut m, &conv.messages);
        conv.info.preview = Some(if m.text.is_empty() {
            m.attachments.join(", ")
        } else {
            m.text.clone()
        });
        conv.info.last_activity_ms = now;
        conv.messages.push(m);
        Ok(())
    }

    /// The bytes and the pace of an attachment of a message in `conversation`.
    fn file_of(
        &self,
        conversation: &ConversationId,
        attachment: &AttachmentId,
    ) -> Result<(Vec<u8>, bool)> {
        let d = lock(&self.data);
        Self::require_sign_in(&d)?;
        let info = d
            .convs
            .iter()
            .find(|c| c.info.id == *conversation)
            .into_iter()
            .flat_map(|c| &c.messages)
            .flat_map(|m| &m.attachment_info)
            .find(|a| a.id == *attachment)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such attachment"))?;
        Ok(match files::blob(&attachment.0) {
            Some(b) => (files::content(&b), b.slow),
            None => (
                b"Synthetic demo content, nothing real is in this file.\n"
                    .iter()
                    .copied()
                    .cycle()
                    .take(usize::try_from(info.size.unwrap_or(0)).unwrap_or(0))
                    .collect(),
                false,
            ),
        })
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
                // A third of the conversations are not verified.
                let unverified = conversation
                    .is_some_and(|c| c.0.bytes().map(usize::from).sum::<usize>() % 3 == 0);
                // Only states a real backend reaches: end-to-end is never post-quantum (R-08).
                EndToEndInfo {
                    enabled: true,
                    method: Some("Megolm/Olm".to_string()),
                    post_quantum: false,
                    verification: if unverified {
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
                true,
            ));
            // The events that mirror busy time into this account (with an origin marker).
            flows.push(flow(
                feature::CALENDAR_SYNC,
                &[own],
                &[DataCategory::Calendar],
                false,
                true,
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
        let mut message = Message {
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
        // The first message of the fifth conversation names the account: the "@ me" view and
        // its badge have something to show from the start.
        if index == 4 && n == 0 {
            message.text = format!("@{} {}", self.display_name, message.text);
            message.mentions_me = true;
        }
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
                // Own actions are told at once; the rest of the pace is the tick's.
                let mut waited = Duration::ZERO;
                let own = loop {
                    let step = (shared.event_every - waited).min(Duration::from_millis(50));
                    tokio::time::sleep(step).await;
                    waited += step;
                    let mut own = std::mem::take(&mut lock(&shared.data).outbox);
                    own.extend(shared.due_ring());
                    if !own.is_empty() || waited >= shared.event_every {
                        break own;
                    }
                };
                if own.is_empty() {
                    tick += 1;
                    queue.extend(shared.tick_events(tick));
                } else {
                    queue.extend(own);
                }
            }
        },
    ))
}

impl DemoBackend {
    /// All conversations, newest first.
    fn sorted_conversations(&self) -> Result<Vec<Conversation>> {
        let d = lock(&self.shared.data);
        Shared::require_sign_in(&d)?;
        self.shared.check_policy(&d)?;
        let mut list: Vec<Conversation> = d.convs.iter().map(|c| c.info.clone()).collect();
        list.sort_by_key(|c| std::cmp::Reverse(c.last_activity_ms));
        Ok(list)
    }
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

    fn set_privacy<'a>(
        &'a self,
        _account: &'a AccountId,
        settings: &'a PrivacySettings,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            Shared::require_sign_in(&lock(&self.shared.data))?;
            *lock(&self.shared.privacy) = settings.clone();
            Ok(())
        })
    }

    fn list_calendars<'a>(
        &'a self,
        _account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<whinchat_protocol::Calendar>>> {
        Box::pin(async move {
            Shared::require_sign_in(&lock(&self.shared.data))?;
            self.shared.require_calendar()?;
            Ok(calendar::DemoCalendar::calendars())
        })
    }

    fn list_events<'a>(
        &'a self,
        _account: &'a AccountId,
        range: whinchat_protocol::TimeRange,
    ) -> BoxFuture<'a, Result<Vec<whinchat_protocol::CalendarEvent>>> {
        Box::pin(async move {
            Shared::require_sign_in(&lock(&self.shared.data))?;
            self.shared.require_calendar()?;
            Ok(self.shared.calendar.events(range, now_ms()))
        })
    }

    fn create_event<'a>(
        &'a self,
        _account: &'a AccountId,
        event: &'a whinchat_protocol::CalendarEvent,
    ) -> BoxFuture<'a, Result<whinchat_protocol::CalendarEvent>> {
        Box::pin(async move {
            Shared::require_sign_in(&lock(&self.shared.data))?;
            self.shared.require_calendar()?;
            self.shared.calendar.create(event)
        })
    }

    fn update_event<'a>(
        &'a self,
        _account: &'a AccountId,
        event: &'a whinchat_protocol::CalendarEvent,
    ) -> BoxFuture<'a, Result<whinchat_protocol::CalendarEvent>> {
        Box::pin(async move {
            Shared::require_sign_in(&lock(&self.shared.data))?;
            self.shared.require_calendar()?;
            self.shared.calendar.update(event)
        })
    }

    fn delete_event<'a>(
        &'a self,
        _account: &'a AccountId,
        _calendar: &'a whinchat_protocol::CalendarId,
        event: &'a whinchat_protocol::CalendarEventId,
        etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            Shared::require_sign_in(&lock(&self.shared.data))?;
            self.shared.require_calendar()?;
            self.shared.calendar.delete(event, etag)
        })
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
                hint: String::new(),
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
            let mut list = self.sorted_conversations()?;
            list.truncate(limit);
            Ok(list)
        })
    }

    fn conversations_page<'a>(
        &'a self,
        _account: &'a AccountId,
        cursor: Option<&'a str>,
        limit: usize,
    ) -> BoxFuture<'a, Result<whinchat_protocol::ConversationPage>> {
        Box::pin(
            async move { whinchat_protocol::page_of(self.sorted_conversations()?, cursor, limit) },
        )
    }

    fn search_conversations<'a>(
        &'a self,
        _account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Conversation>>> {
        Box::pin(async move {
            Ok(whinchat_protocol::search_titles(
                self.sorted_conversations()?,
                query,
                limit,
            ))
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

    fn send_message_with<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if message.text.trim().is_empty() {
                return Err(Error::new(ErrorKind::InvalidInput, "empty message"));
            }
            self.shared.push_own(conversation, |m, quoted| {
                (m.text, m.mentions) = shown(message);
                m.reply_to = message.reply_to.as_ref().map(|id| {
                    let q = quoted.iter().find(|q| q.id == *id);
                    ReplyRef {
                        id: id.clone(),
                        sender_name: q.map(|q| q.sender.name.clone()),
                        preview: q.map(|q| q.text.chars().take(80).collect()),
                    }
                });
            })
        })
    }

    fn edit_message<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        text: &'a str,
        mentions: &'a [Mention],
    ) -> BoxFuture<'a, Result<()>> {
        let edit = OutgoingMessage {
            text: text.to_string(),
            mentions: mentions.to_vec(),
            ..OutgoingMessage::default()
        };
        Box::pin(async move {
            self.edit_message_with(account, conversation, message, &edit)
                .await
        })
    }

    fn edit_message_with<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        edit: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if edit.text.trim().is_empty() {
                return Err(Error::new(ErrorKind::InvalidInput, "empty message"));
            }
            let mut d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            let m = Shared::find(&mut d, conversation, message)?;
            if !m.from_me {
                return Err(Error::new(ErrorKind::PermissionDenied, "not your message"));
            }
            (m.text, m.mentions) = shown(edit);
            m.edited = true;
            Ok(())
        })
    }

    fn delete_message<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let mut d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            if !Shared::find(&mut d, conversation, message)?.from_me {
                return Err(Error::new(ErrorKind::PermissionDenied, "not your message"));
            }
            if let Some(c) = d.convs.iter_mut().find(|c| c.info.id == *conversation) {
                c.messages.retain(|m| m.id != *message);
            }
            Ok(())
        })
    }

    fn react<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        emoji: &'a str,
        action: ReactionAction,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let mut d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            let m = Shared::find(&mut d, conversation, message)?;
            let at = m.reactions.iter().position(|r| r.emoji == emoji);
            match (action, at) {
                (ReactionAction::Add, Some(i)) if !m.reactions[i].mine => {
                    m.reactions[i].count += 1;
                    m.reactions[i].mine = true;
                }
                (ReactionAction::Add, None) => m.reactions.push(Reaction {
                    emoji: emoji.to_string(),
                    count: 1,
                    mine: true,
                }),
                (ReactionAction::Remove, Some(i)) if m.reactions[i].mine => {
                    m.reactions[i].count -= 1;
                    m.reactions[i].mine = false;
                    if m.reactions[i].count == 0 {
                        m.reactions.remove(i);
                    }
                }
                _ => {}
            }
            Ok(())
        })
    }

    fn create_poll<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        poll: &'a whinchat_protocol::NewPoll,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.shared.create_poll(conversation, poll) })
    }

    fn vote_poll<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        options: &'a [String],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.shared.vote_poll(conversation, message, options) })
    }

    fn close_poll<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.shared.close_poll(conversation, message) })
    }

    fn start_call<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        kind: whinchat_protocol::CallKind,
    ) -> BoxFuture<'a, Result<whinchat_protocol::CallInfo>> {
        Box::pin(async move { self.shared.start_call(conversation, kind) })
    }

    fn accept_call<'a>(
        &'a self,
        _account: &'a AccountId,
        call: &'a whinchat_protocol::CallId,
        _kind: whinchat_protocol::CallKind,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.shared.accept_call(call) })
    }

    fn decline_call<'a>(
        &'a self,
        _account: &'a AccountId,
        call: &'a whinchat_protocol::CallId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.shared.end_call(call) })
    }

    fn hangup<'a>(
        &'a self,
        _account: &'a AccountId,
        call: &'a whinchat_protocol::CallId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.shared.end_call(call) })
    }

    fn send_call_signal<'a>(
        &'a self,
        _account: &'a AccountId,
        call: &'a whinchat_protocol::CallId,
        _peer: &'a str,
        signal: &'a whinchat_protocol::CallSignal,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.shared.call_signal(call, signal) })
    }

    fn call_ice_servers<'a>(
        &'a self,
        _account: &'a AccountId,
    ) -> BoxFuture<'a, Result<Vec<whinchat_protocol::IceServer>>> {
        Box::pin(async move { Ok(Shared::ice_servers()) })
    }

    fn pin_message<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.shared.pin(conversation, message, true) })
    }

    fn unpin_message<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.shared.pin(conversation, message, false) })
    }

    fn list_pinned<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Vec<Message>>> {
        Box::pin(async move { self.shared.pinned(conversation) })
    }

    fn send_in_thread<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        root: &'a MessageId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.shared.send_in_thread(conversation, root, message) })
    }

    fn search_people<'a>(
        &'a self,
        _account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Person>>> {
        Box::pin(async move {
            let q = query.trim().to_lowercase();
            Ok(OTHERS
                .iter()
                .chain(NEW_NAMES.iter())
                .filter(|n| n.to_lowercase().contains(&q))
                .take(limit)
                .map(|n| {
                    let slug = n.to_lowercase().replace(' ', "-");
                    Person {
                        id: AccountId(slug.clone()),
                        display_name: (*n).to_string(),
                        detail: Some(format!("{slug}@example.invalid")),
                    }
                })
                .collect())
        })
    }

    fn send_attachment<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        upload: &'a AttachmentUpload,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if upload.size > DEMO_MAX_ATTACHMENT {
                return Err(Error::new(ErrorKind::InvalidInput, "file too big"));
            }
            let ok = match &upload.bytes_source {
                AttachmentSource::Inline(b) => b.len() as u64 == upload.size,
                AttachmentSource::Path(_) => true,
                _ => false,
            };
            if !ok {
                return Err(Error::new(ErrorKind::InvalidInput, "size does not match"));
            }
            // A sent file is kept as a name and a size only; a download of it
            // shows invented text of that size.
            // (`push_own` holds the data lock: the closure must not take it again.)
            self.shared.push_own(conversation, |m, _| {
                m.attachments = vec![upload.name.clone()];
                // A voice message plays the demo's tone again; other files are invented text.
                let voice = upload.voice.is_some();
                m.attachment_info = vec![Attachment {
                    id: AttachmentId(if voice {
                        "demo-voice".to_string()
                    } else {
                        format!("demo-sent-{}", m.id.0)
                    }),
                    name: upload.name.clone(),
                    mime: upload.mime.clone(),
                    size: Some(upload.size),
                    kind: if voice {
                        whinchat_protocol::AttachmentKind::Audio
                    } else {
                        whinchat_protocol::AttachmentKind::Other
                    },
                    thumbnail_available: false,
                }];
            })
        })
    }

    fn fetch_attachment<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        Box::pin(async move {
            let (bytes, slow) = self.shared.file_of(conversation, attachment)?;
            files::stream(bytes, max_bytes.min(DEMO_MAX_ATTACHMENT), slow)
        })
    }

    fn fetch_thumbnail<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        attachment: &'a AttachmentId,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<BoxStream<'static, Result<AttachmentChunk>>>> {
        Box::pin(async move {
            let (bytes, _) = self.shared.file_of(conversation, attachment)?;
            if !files::blob(&attachment.0).is_some_and(|b| b.image) {
                return Err(Error::new(ErrorKind::NotFound, "no preview"));
            }
            files::stream(bytes, max_bytes, false)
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

    fn mark_unread<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        unread: bool,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if !self.shared.capabilities().mark_unread {
                return Err(Error::new(ErrorKind::Unsupported, "no mark as unread"));
            }
            let mut d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            if let Some(c) = d.convs.iter_mut().find(|c| c.info.id == *conversation) {
                c.info.unread = if unread { c.info.unread.max(1) } else { 0 };
            }
            Ok(())
        })
    }

    fn set_muted<'a>(
        &'a self,
        _account: &'a AccountId,
        conversation: &'a ConversationId,
        mute: whinchat_protocol::MuteSetting,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if !self.shared.capabilities().mute_chats {
                return Err(Error::new(ErrorKind::Unsupported, "no mute"));
            }
            let mut d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            if let Some(c) = d.convs.iter_mut().find(|c| c.info.id == *conversation) {
                c.info.muted = mute != whinchat_protocol::MuteSetting::Off;
            }
            Ok(())
        })
    }

    fn presence<'a>(&'a self, _account: &'a AccountId) -> BoxFuture<'a, Result<Presence>> {
        Box::pin(async move {
            let d = lock(&self.shared.data);
            Shared::require_sign_in(&d)?;
            Ok(if self.shared.on(feature::PRESENCE) {
                d.presence
            } else {
                Presence::Unknown
            })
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
            if !self.shared.on(feature::PRESENCE) {
                return Err(Error::new(ErrorKind::PermissionDenied, "presence off"));
            }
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

    /// A sent file comes back in the list; sending it took a lock the demo already held.
    #[test]
    fn a_sent_file_is_listed_without_a_lockup() {
        let b = Arc::new(demo());
        let (tx, rx) = std::sync::mpsc::channel();
        let sender = b.clone();
        std::thread::spawn(move || {
            let c = futures::executor::block_on(sender.conversations(&acct(), 8))
                .unwrap()
                .remove(0)
                .id;
            let up = AttachmentUpload {
                name: "a.txt".into(),
                mime: "text/plain".into(),
                size: 3,
                bytes_source: AttachmentSource::Inline(b"abc".to_vec()),
                voice: None,
            };
            let sent = futures::executor::block_on(sender.send_attachment(&acct(), &c, &up));
            let _ = tx.send((sent, c));
        });
        let (sent, c) = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the demo locked up");
        sent.unwrap();
        let list = futures::executor::block_on(b.messages(&acct(), &c, 50)).unwrap();
        let file = list.iter().rev().find(|m| m.attachments == ["a.txt"]);
        assert!(file.is_some_and(|m| m.attachment_info[0].id.0.starts_with("demo-sent-")));
    }

    /// The shared contract of the backends (no network here, so no request is counted).
    #[tokio::test]
    async fn the_demo_keeps_the_contract() {
        use whinchat_protocol::contract::{self, Fixture};
        let b = demo();
        let c = b.conversations(&acct(), 8).await.unwrap().remove(0).id;
        b.send_message(&acct(), &c, "mine").await.unwrap();
        let up = AttachmentUpload {
            name: "a.txt".into(),
            mime: "text/plain".into(),
            size: 20,
            bytes_source: AttachmentSource::Inline(vec![b'a'; 20]),
            voice: None,
        };
        b.send_attachment(&acct(), &c, &up).await.unwrap();
        let list = b.messages(&acct(), &c, 50).await.unwrap();
        let mine = list.iter().rev().find(|m| m.from_me && m.text == "mine");
        let file = list.iter().rev().find_map(|m| m.attachment_info.first());
        // What the demo invents for a file it was sent.
        let bytes = b"Synthetic demo content, nothing real is in this file.\n"
            .iter()
            .copied()
            .cycle()
            .take(20)
            .collect();
        contract::all(&Fixture {
            backend: &b,
            account: acct(),
            conversation: c.clone(),
            own_message: mine.unwrap().id.clone(),
            attachment: Some((file.unwrap().id.clone(), bytes)),
            requests: None,
        })
        .await;
    }

    #[tokio::test]
    async fn mark_unread_and_mute_work_where_the_account_offers_them() {
        let b = demo();
        assert!(b.capabilities().mark_unread && b.capabilities().mute_chats);
        let c = b.conversations(&acct(), 8).await.unwrap().remove(0).id;
        b.mark_unread(&acct(), &c, true).await.unwrap();
        b.set_muted(&acct(), &c, whinchat_protocol::MuteSetting::Forever)
            .await
            .unwrap();
        let row = b
            .conversations(&acct(), 8)
            .await
            .unwrap()
            .into_iter()
            .find(|x| x.id == c)
            .unwrap();
        assert!(row.unread >= 1 && row.muted);
        b.set_muted(&acct(), &c, whinchat_protocol::MuteSetting::Off)
            .await
            .unwrap();
        assert!(
            !b.conversations(&acct(), 8)
                .await
                .unwrap()
                .iter()
                .any(|x| x.id == c && x.muted)
        );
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

    #[test]
    fn the_accounts_differ_in_formatting() {
        let f = DemoFactory;
        let caps: Vec<_> = f
            .profiles()
            .iter()
            .map(|p| f.create(p).unwrap().capabilities().rich_text)
            .collect();
        assert_eq!(caps[0], whinchat_protocol::RichText::all());
        assert!(caps[1].bold && caps[1].links && !caps[1].underline && !caps[1].color);
        assert_eq!(caps[2], whinchat_protocol::RichText::default());
    }

    #[tokio::test]
    async fn a_formatted_message_and_its_edit_keep_their_formatting() {
        let b = demo();
        let c = b.conversations(&acct(), 1).await.unwrap().remove(0).id;
        let source = "**bold** and <u>under</u>";
        let doc = whinchat_protocol::richtext::Document::parse(source, &[], false);
        let msg = OutgoingMessage {
            text: doc.to_plain(),
            format: Some(doc),
            ..OutgoingMessage::default()
        };
        b.send_message_with(&acct(), &c, &msg).await.unwrap();
        let last = b.messages(&acct(), &c, 100).await.unwrap().pop().unwrap();
        assert_eq!(last.text, source);
        let edit = OutgoingMessage {
            text: "now plain".to_string(),
            ..OutgoingMessage::default()
        };
        b.edit_message_with(&acct(), &c, &last.id, &edit)
            .await
            .unwrap();
        let last = b.messages(&acct(), &c, 100).await.unwrap().pop().unwrap();
        assert!(last.edited && last.text == "now plain");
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

    /// The call events of the stream, until `stop` says it had enough.
    async fn call_events(
        s: &mut BoxStream<'static, Event>,
        stop: impl Fn(&whinchat_protocol::CallEvent) -> bool,
    ) -> Vec<whinchat_protocol::CallEvent> {
        let mut out = Vec::new();
        for _ in 0..200 {
            if let Some(Event::Call(c)) = s.next().await {
                let done = stop(&c);
                out.push(c);
                if done {
                    return out;
                }
            }
        }
        panic!("the call events did not come: {out:?}");
    }

    async fn direct(b: &DemoBackend, acct: &AccountId) -> ConversationId {
        b.conversations(acct, 50)
            .await
            .unwrap()
            .into_iter()
            .find(|c| c.kind == ConversationKind::Direct)
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn the_scripted_peer_answers_an_outgoing_call() {
        use whinchat_protocol::{CallEvent, CallKind, CallSecurity, CallSignal, RemoteEvent};
        let spec = SPECS
            .iter()
            .find(|s| s.level == DemoLevel::Encrypted)
            .unwrap();
        let b = demo_of(spec);
        let acct = AccountId(format!("{}-account", spec.profile));
        let caps = b.capabilities();
        assert!(caps.call_audio && caps.call_video && caps.call_screen_share);
        assert_eq!(caps.call_security, CallSecurity::TransportOnly);
        let mut s = b.events(&acct).await.unwrap();
        let info = b
            .start_call(&acct, &direct(&b, &acct).await, CallKind::Video)
            .await
            .unwrap();
        assert!(!info.group && info.kind == CallKind::Video);
        // The peer says nothing before it has the offer.
        let offer = CallSignal::Offer(whinchat_media::synthetic::sample_sdp(
            whinchat_media::proto::SdpKind::Offer,
            true,
        ));
        b.send_call_signal(&acct, &info.id, "", &offer)
            .await
            .unwrap();
        let got = call_events(&mut s, |c| {
            matches!(
                c,
                CallEvent::Signal {
                    signal: CallSignal::EndOfCandidates,
                    ..
                }
            )
        })
        .await;
        assert!(matches!(
            got[0],
            CallEvent::Remote {
                event: RemoteEvent::Accepted,
                ..
            }
        ));
        assert!(matches!(
            &got[1],
            CallEvent::Signal { signal: CallSignal::Answer(a), .. } if a.contains("m=video")
        ));
        // Not the post-quantum account: no end-to-end claim.
        assert!(!got.iter().any(|c| matches!(c, CallEvent::Security { .. })));
        b.hangup(&acct, &info.id).await.unwrap();
        // A call that is over gets no more answers.
        b.send_call_signal(&acct, &info.id, "", &offer)
            .await
            .unwrap();
        assert!(lock(&b.shared.data).outbox.is_empty());
    }

    #[tokio::test]
    async fn no_demo_account_claims_end_to_end_calls() {
        use whinchat_protocol::{CallEvent, CallKind, CallSecurity, CallSignal};
        for spec in &SPECS {
            // The unprotected account refuses everything that is not encrypted, calls included.
            if spec.level == DemoLevel::Unprotected {
                continue;
            }
            let b = demo_of(spec);
            assert_eq!(b.capabilities().call_security, CallSecurity::TransportOnly);
            let acct = AccountId(format!("{}-account", spec.profile));
            let mut s = b.events(&acct).await.unwrap();
            let conv = b
                .conversations(&acct, 50)
                .await
                .unwrap()
                .into_iter()
                .find(|c| c.kind == ConversationKind::Direct)
                .unwrap()
                .id;
            let info = b.start_call(&acct, &conv, CallKind::Audio).await.unwrap();
            let offer = CallSignal::Offer(whinchat_media::synthetic::sample_sdp(
                whinchat_media::proto::SdpKind::Offer,
                false,
            ));
            b.send_call_signal(&acct, &info.id, "", &offer)
                .await
                .unwrap();
            let got = call_events(&mut s, |c| {
                matches!(
                    c,
                    CallEvent::Signal {
                        signal: CallSignal::EndOfCandidates,
                        ..
                    }
                )
            })
            .await;
            assert!(
                !got.iter().any(|c| matches!(c, CallEvent::Security { .. })),
                "{}",
                spec.profile
            );
        }
    }

    #[tokio::test]
    async fn a_scripted_incoming_call_rings_once_with_its_offer() {
        use whinchat_protocol::{CallDirection, CallEvent, CallKind, CallSignal};
        let b = demo();
        lock(&b.shared.data).calls = calls::Calls::with_ring(Some((
            std::time::Instant::now() + Duration::from_millis(30),
            CallKind::Audio,
        )));
        let mut s = b.events(&acct()).await.unwrap();
        let got = call_events(&mut s, |c| {
            matches!(
                c,
                CallEvent::Signal {
                    signal: CallSignal::EndOfCandidates,
                    ..
                }
            )
        })
        .await;
        let CallEvent::Incoming(info) = &got[0] else {
            panic!("the call rings first: {got:?}");
        };
        assert_eq!(info.direction, CallDirection::Incoming);
        assert!(matches!(
            &got[1],
            CallEvent::Signal {
                signal: CallSignal::Offer(_),
                ..
            }
        ));
        // Once: the account does not ring again.
        assert!(lock(&b.shared.data).calls.ring_is_spent());
        // And it can be answered and ended like a real one.
        b.accept_call(&acct(), &info.id, CallKind::Audio)
            .await
            .unwrap();
        b.hangup(&acct(), &info.id).await.unwrap();
        assert!(
            b.accept_call(&acct(), &info.id, CallKind::Audio)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn notes_cannot_be_called() {
        let b = demo();
        let notes = b
            .conversations(&acct(), 50)
            .await
            .unwrap()
            .into_iter()
            .find(|c| c.kind == ConversationKind::Notes)
            .unwrap()
            .id;
        let e = b
            .start_call(&acct(), &notes, whinchat_protocol::CallKind::Audio)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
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
        use whinchat_protocol::ProtectionLevel::{Encrypted, EndToEnd, Unprotected};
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
        // No real backend negotiates post-quantum end-to-end encryption (R-08).
        assert_eq!(levels, [EndToEnd, Encrypted, Unprotected]);
        let b = f.create("demo-alpha").unwrap();
        let a = b.accounts().await.unwrap().remove(0).id;
        for c in b.conversations(&a, 50).await.unwrap() {
            let e2e = b.security(&a, Some(&c.id)).await.unwrap().end_to_end;
            assert!(!e2e.post_quantum && e2e.method.as_deref() == Some("Megolm/Olm"));
        }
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

    #[tokio::test]
    async fn the_list_comes_in_pages_and_the_search_finds_titles() {
        let b = demo();
        assert!(b.capabilities().conversation_paging && b.capabilities().conversation_search);
        let all = b.conversations(&acct(), 50).await.unwrap();
        let first = b.conversations_page(&acct(), None, 3).await.unwrap();
        let second = b
            .conversations_page(&acct(), first.next.as_deref(), 50)
            .await
            .unwrap();
        assert_eq!(second.next, None);
        let paged: Vec<_> = first
            .conversations
            .into_iter()
            .chain(second.conversations)
            .collect();
        assert_eq!(paged, all);
        let e = b
            .conversations_page(&acct(), Some("x"), 3)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        let named = all.iter().find(|c| !c.title.is_empty()).unwrap();
        let found = b
            .search_conversations(&acct(), &named.title, 5)
            .await
            .unwrap();
        assert!(found.iter().any(|c| c.id == named.id));
    }
}

#[cfg(test)]
mod calendar_tests {
    use super::*;
    use whinchat_protocol::{BusyStatus, CalendarEvent, TimeRange};

    async fn events(p: &str) -> Vec<CalendarEvent> {
        let b = DemoFactory.create(p).unwrap();
        let a = AccountId(format!("{p}-account"));
        let now = now_ms();
        b.list_events(
            &a,
            TimeRange {
                start_ms: now - 86_400_000,
                end_ms: now + 14 * 86_400_000,
            },
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn the_work_and_the_private_account_have_appointments_that_overlap() {
        let (w, p) = (events("demo-alpha").await, events("demo-beta").await);
        assert!(w.len() >= 5 && p.len() >= 5);
        let overlap = w.iter().any(|a| {
            !a.all_day
                && p.iter()
                    .any(|b| !b.all_day && a.start_ms < b.end_ms && b.start_ms < a.end_ms)
        });
        assert!(overlap, "the demo shows a conflict between the accounts");
        assert!(w.iter().any(|e| e.title.is_none()), "one hidden title");
        assert!(w.iter().all(|e| e.origin_marker.is_none()));
    }

    #[tokio::test]
    async fn the_account_without_a_calendar_offers_none_and_blocks_can_be_made_and_removed() {
        let c = DemoFactory.create("demo-gamma").unwrap();
        assert!(!c.capabilities().calendar_read);
        let a = DemoFactory.create("demo-alpha").unwrap();
        let acct = AccountId("demo-alpha-account".into());
        let block = CalendarEvent {
            title: Some("Busy".into()),
            busy_status: BusyStatus::Busy,
            origin_marker: Some("wcb1.00.00".into()),
            ..CalendarEvent::default()
        };
        let made = a.create_event(&acct, &block).await.unwrap();
        assert_eq!(
            a.create_event(&acct, &block).await.unwrap_err().kind(),
            ErrorKind::Conflict
        );
        a.delete_event(&acct, &made.calendar_id, &made.id, made.etag.as_deref())
            .await
            .unwrap();
        assert_eq!(
            a.delete_event(&acct, &made.calendar_id, &made.id, None)
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::NotFound
        );
    }
}
