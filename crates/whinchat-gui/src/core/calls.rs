//! Voice and video calls in the core: the state of every call, the checks that come before one
//! starts, and the log of what happened (`docs/calls-architecture.md`).
//!
//! This file is the pure part (no I/O, no Qt): the book of calls with its state machine
//! (`whinchat_protocol::calls`), the gate that refuses a call when the backend cannot or the
//! organisation's policy does not allow it, and the in-memory log. The hub's side that talks to
//! the backend and the media process is `hub/calls.rs`.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;

use whinchat_media::proto::{MediaStats, PathKind};
use whinchat_policy::PolicyView;
use whinchat_protocol::{
    Block, CallDirection, CallId, CallInfo, CallInput, CallKind, CallNotice, CallPeer,
    CallSecurity, CallState, Capabilities, EndReason, InvalidTransition, NoticeKind,
};

/// How many calls can exist at once (a call that is over leaves the book at once).
pub const MAX_CALLS: usize = 8;
/// How many log entries are kept in memory.
pub const MAX_LOG: usize = 200;
/// The most call hints (`CallEvent::Notice`) kept: one per conversation, the newest ones.
pub const MAX_NOTICES: usize = 20;
/// How many signals of a call that is still ringing are held until it is answered.
pub const MAX_BUFFERED_SIGNALS: usize = 128;

/// Where the media of a call is made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MediaMode {
    /// No media process: a call can be rung but never connects (`EndReason::Failed(Media)`).
    #[default]
    Off,
    /// The synthetic engine in this process: no device, no network (`--demo`, tests).
    Synthetic,
    /// The sandboxed `whinchat-media` program at this path.
    Process(PathBuf),
}

impl MediaMode {
    /// Whether there is an engine that can carry a call (`Off` has none).
    #[must_use]
    pub fn has_engine(&self) -> bool {
        !matches!(self, Self::Off)
    }

    /// The mode of a run: the synthetic engine only in the demo, else the sandboxed program if it
    /// is there, else none. A real backend is never connected to the synthetic engine.
    #[must_use]
    pub fn for_run(demo: bool, program: Option<PathBuf>) -> Self {
        if demo {
            Self::Synthetic
        } else {
            program
                .filter(|p| p.is_file())
                .map_or(Self::Off, Self::Process)
        }
    }
}

/// The timers of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    /// An incoming call rings this long, then it is missed.
    pub ring: Duration,
    /// An outgoing call rings this long, then it ends without an answer.
    pub calling: Duration,
    /// A call that was answered has this long to get media.
    pub connecting: Duration,
    /// A call that lost its route has this long to get it back.
    pub reconnecting: Duration,
    /// A route that stays lost this long does not come back by itself: the side that made the
    /// offer asks the media engine for an ICE restart (once per outage).
    pub ice_restart: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            ring: Duration::from_secs(45),
            calling: Duration::from_secs(60),
            connecting: Duration::from_secs(30),
            reconnecting: Duration::from_secs(30),
            ice_restart: Duration::from_secs(8),
        }
    }
}

/// How the core handles calls.
#[derive(Clone, Debug)]
pub struct CallsConfig {
    pub media: MediaMode,
    pub timeouts: Timeouts,
    /// The network pump (the defaults are the real sockets and the process's network settings).
    pub net: super::hub::calls_net::NetSetup,
    /// Which microphones, speakers, cameras and screens calls use (synthetic unless the program's
    /// `main` says otherwise).
    pub devices: super::devices::DevicesConfig,
    /// Where changes of the local network come from (none: a lost route is only found by its
    /// timeout; the program's `main` sets the system's watcher for a real run).
    pub net_watch: Option<std::sync::Arc<dyn super::netwatch::NetWatch>>,
}

impl Default for CallsConfig {
    fn default() -> Self {
        Self {
            media: MediaMode::default(),
            timeouts: Timeouts::default(),
            // The program gathers its relay candidates through the pump (tests opt in themselves).
            net: super::hub::calls_net::NetSetup {
                gather: true,
                ..Default::default()
            },
            devices: super::devices::DevicesConfig::default(),
            net_watch: None,
        }
    }
}

/// A user action on calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallCommand {
    /// Rings a conversation (or joins its running call).
    Start {
        account: String,
        conversation: String,
        kind: CallKind,
    },
    /// Answers a ringing call; `kind` is what this side sends.
    Accept {
        account: String,
        call: String,
        kind: CallKind,
    },
    Decline {
        account: String,
        call: String,
    },
    /// Ends a call, or cancels one that rings out.
    Hangup {
        account: String,
        call: String,
    },
    SetMute {
        account: String,
        call: String,
        muted: bool,
    },
    SetVideo {
        account: String,
        call: String,
        enabled: bool,
    },
    /// Asks to share the screen (or to stop). The hub checks the backend and the policy; the
    /// capture itself is not part of the call core.
    SetScreenShare {
        account: String,
        call: String,
        enabled: bool,
    },
    /// Silences the ring tone of a ringing call (Esc in the ring window); the call goes on ringing
    /// without sound.
    Silence {
        account: String,
        call: String,
    },
    /// The missed calls of an account (`""`: all accounts) were looked at.
    MarkSeen {
        account: String,
    },
    /// One choice of the settings page "Calls" (`CallPrefs::set`).
    SetPref {
        key: String,
        value: String,
    },
}

/// Why a call is refused before it exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The backend does not offer it (`Capabilities`).
    Unsupported,
    /// The organisation's policy forbids it.
    Policy,
    /// This program has no real media engine (the media program was not found): a call could be
    /// signalled but never carry sound, and the synthetic engine must never talk to a real
    /// backend. Nothing is sent to the backend.
    NoEngine,
}

impl Refusal {
    /// What the log says about it.
    #[must_use]
    pub fn reason(self) -> Option<EndReason> {
        match self {
            Self::Policy => Some(EndReason::PolicyBlocked),
            Self::NoEngine => Some(EndReason::Failed(whinchat_protocol::CallError::Media)),
            Self::Unsupported => None,
        }
    }
}

/// Whether a call of `kind` may start or be answered: the backend's abilities first (a backend
/// without calls is not a policy matter), then the organisation's policy.
///
/// # Errors
/// [`Refusal`].
pub fn gate(
    caps: &Capabilities,
    policy: &PolicyView,
    media: &MediaMode,
    kind: CallKind,
) -> Result<(), Refusal> {
    if !caps.call_audio || (kind == CallKind::Video && !caps.call_video) {
        return Err(Refusal::Unsupported);
    }
    if !media.has_engine() {
        return Err(Refusal::NoEngine);
    }
    if !policy.calls_allowed() || (kind == CallKind::Video && !policy.call_video_allowed()) {
        return Err(Refusal::Policy);
    }
    Ok(())
}

/// How a call in the log ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogOutcome {
    /// Nobody answered an incoming call.
    Missed,
    Ended(EndReason),
}

/// Why the network rules refused (part of) a call's network use. Shown with the end of the call, so
/// the person knows what to change; no address, no host name, no credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetBlock {
    /// The organisation's deny list names the call server.
    DeniedHost,
    /// A proxy is required and the call server cannot be reached through one.
    ProxyRequired,
    /// The proxy setting does not check out.
    ProxySetting,
    /// A proxy applies, and a proxy cannot carry UDP: only a TURN relay over TCP or TLS can.
    ProxyNoUdp,
    /// The address (or the name that stands for it) may not be contacted: a local network, a
    /// loopback, a link-local address, an address spelled into a name.
    Address,
    /// "Hide my IP address" is on and the server offers no relay.
    NoRelay,
    /// "Hide my IP address" is on: direct routes are not used.
    DirectForbidden,
}

impl NetBlock {
    /// The text key of the message (`call-net-*` in `gui.ftl`).
    #[must_use]
    pub fn text_key(self) -> &'static str {
        match self {
            Self::DeniedHost => "call-net-denied-host",
            Self::ProxyRequired => "call-net-proxy-required",
            Self::ProxySetting => "call-net-proxy-setting",
            Self::ProxyNoUdp => "call-net-proxy-no-udp",
            Self::Address => "call-net-address",
            Self::NoRelay => "call-net-no-relay",
            Self::DirectForbidden => "call-net-direct-forbidden",
        }
    }
}

/// Whether the peer sees this device's address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallRoute {
    /// Not known yet (the call has no route).
    #[default]
    Unknown,
    /// Straight to the peer: the peer sees this device's address.
    Direct,
    /// Through a relay: the peer sees the relay's address.
    Relayed,
}

/// One line of the call log. No media, no text of the call: who, when, how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub account: String,
    pub call: CallId,
    pub conversation: String,
    pub peer: String,
    pub direction: CallDirection,
    pub kind: CallKind,
    pub outcome: LogOutcome,
    /// What the network rules refused during the call, if they did.
    pub net_block: Option<NetBlock>,
    /// When the call began (milliseconds since the Unix epoch).
    pub started_ms: i64,
    /// How long it carried media, in milliseconds; 0 for a call that never connected.
    pub duration_ms: i64,
    /// The person has seen this line (only missed calls start unseen).
    pub seen: bool,
}

/// How good the connection of a call is, from the counters of the media process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallQuality {
    /// Nothing measured yet.
    #[default]
    Unknown,
    Good,
    Fair,
    Poor,
}

impl CallQuality {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Good => "good",
            Self::Fair => "fair",
            Self::Poor => "poor",
        }
    }
}

/// The quality of a call from its counters: the round trip and the share of audio packets that
/// were lost. Plain numbers; the thresholds are those of common call clients.
#[must_use]
pub fn quality_of(stats: &MediaStats) -> CallQuality {
    let seen = stats
        .audio_frames_received
        .saturating_add(stats.packets_lost);
    if stats.rtt_ms.is_none() && seen == 0 {
        return CallQuality::Unknown;
    }
    // Per mille, so that no float is needed.
    let loss = stats
        .packets_lost
        .saturating_mul(1000)
        .checked_div(seen)
        .unwrap_or(0);
    let rtt = stats.rtt_ms.unwrap_or(0);
    if rtt >= 400 || loss >= 80 {
        CallQuality::Poor
    } else if rtt >= 150 || loss >= 20 {
        CallQuality::Fair
    } else {
        CallQuality::Good
    }
}

/// A hint about a call on a service where this program cannot take part (the person answers in
/// the service's own program). Information only: no call, no media, no accept or decline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoticeRow {
    pub account: String,
    pub conversation: String,
    pub kind: CallKind,
    pub peer: String,
    pub what: NoticeKind,
    pub at_ms: i64,
}

/// A call that exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub account: String,
    pub info: CallInfo,
    pub state: CallState,
    pub started_ms: i64,
    /// When media first flowed.
    pub active_ms: Option<i64>,
    /// What the media transport reached (the media process says `TransportOnly` at most).
    pub transport: CallSecurity,
    /// What the backend reached or expects (end-to-end only if it says so).
    pub backend: CallSecurity,
    pub path: Option<PathKind>,
    /// The media can only be relayed: "hide my IP address" is on, or the network rules (a proxy, a
    /// required proxy) leave no direct route. Set when the media session opens.
    pub relayed_only: bool,
    /// "Hide my IP address" was in force when the call began.
    pub hide_ip: bool,
    /// The first thing the network rules refused (kept for the log).
    pub net_block: Option<NetBlock>,
    pub muted: bool,
    pub video_on: bool,
    pub peers: Vec<CallPeer>,
    pub quality: CallQuality,
    pub rtt_ms: Option<u32>,
    /// The rules for notifications held the ring back: no window, no sound.
    pub silent: bool,
    /// The person silenced the ring (Esc in the ring window): no more sound, the call still rings
    /// in its window and the list.
    pub hushed: bool,
    /// The screen is shared in this call: the person chose in the system's dialog and pictures
    /// flow. Set only from what the screen device reports, never from the request alone.
    pub sharing: bool,
    /// The person asked to share and the system's dialog has not been answered yet.
    pub share_asking: bool,
    /// The text key of why the last request did not start or ended (`""`: nothing to say).
    pub screen_note: &'static str,
}

impl Record {
    /// The person wants the screen shared (asked, or live): the device host keeps it open.
    #[must_use]
    pub fn wants_screen(&self) -> bool {
        self.sharing || self.share_asking
    }

    /// Whether the peer sees this device's address: a relay-only call never does, otherwise the
    /// path the media process reports.
    #[must_use]
    pub fn route(&self) -> CallRoute {
        if self.relayed_only {
            return if self.active_ms.is_some() || self.path.is_some() {
                CallRoute::Relayed
            } else {
                CallRoute::Unknown
            };
        }
        match self.path {
            Some(PathKind::Direct) => CallRoute::Direct,
            Some(PathKind::Relay) => CallRoute::Relayed,
            None => CallRoute::Unknown,
        }
    }

    /// The level to show: the strongest that was really negotiated. A backend's expectation at
    /// the start of the call (`CallInfo::security`) is not a negotiation: until the media
    /// transport is up, only what the backend reported with `CallEvent::Security` counts, which
    /// is why the record starts both at `None`.
    #[must_use]
    pub fn security(&self) -> CallSecurity {
        self.transport.max(self.backend)
    }
}

/// Why the book refuses to take a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BookError {
    Duplicate,
    TooMany,
}

/// The calls that exist and the log of the calls that are over.
#[derive(Debug, Default)]
pub struct CallBook {
    calls: Vec<Record>,
    log: VecDeque<LogEntry>,
    notices: VecDeque<NoticeRow>,
}

impl CallBook {
    /// Adds a call in its first state.
    ///
    /// # Errors
    /// [`BookError`].
    pub fn insert(&mut self, account: &str, info: CallInfo, now_ms: i64) -> Result<(), BookError> {
        if self.get(account, &info.id).is_some() {
            return Err(BookError::Duplicate);
        }
        if self.calls.len() >= MAX_CALLS {
            return Err(BookError::TooMany);
        }
        let state = CallState::initial(info.direction);
        self.calls.push(Record {
            account: account.to_string(),
            video_on: info.kind == CallKind::Video,
            state,
            started_ms: now_ms,
            active_ms: None,
            transport: CallSecurity::None,
            backend: CallSecurity::None,
            path: None,
            relayed_only: false,
            hide_ip: false,
            net_block: None,
            muted: false,
            peers: Vec::new(),
            quality: CallQuality::Unknown,
            rtt_ms: None,
            silent: false,
            hushed: false,
            sharing: false,
            share_asking: false,
            screen_note: "",
            info,
        });
        Ok(())
    }

    #[must_use]
    pub fn get(&self, account: &str, call: &CallId) -> Option<&Record> {
        self.calls
            .iter()
            .find(|r| r.account == account && &r.info.id == call)
    }

    pub fn get_mut(&mut self, account: &str, call: &CallId) -> Option<&mut Record> {
        self.calls
            .iter_mut()
            .find(|r| r.account == account && &r.info.id == call)
    }

    #[must_use]
    pub fn calls(&self) -> &[Record] {
        &self.calls
    }

    #[must_use]
    pub fn log(&self) -> &VecDeque<LogEntry> {
        &self.log
    }

    /// Moves a call by one input. A call that reaches an end leaves the book and enters the log
    /// (the entry is returned). `None` when there is no such call or the input does not apply.
    pub fn apply(
        &mut self,
        account: &str,
        call: &CallId,
        input: CallInput,
        now_ms: i64,
    ) -> Result<Applied, ApplyError> {
        let pos = self
            .calls
            .iter()
            .position(|r| r.account == account && &r.info.id == call)
            .ok_or(ApplyError::Unknown)?;
        let next = self.calls[pos]
            .state
            .apply(input)
            .map_err(ApplyError::Invalid)?;
        let rec = &mut self.calls[pos];
        rec.state = next;
        if next == CallState::Active && rec.active_ms.is_none() {
            rec.active_ms = Some(now_ms);
        }
        if !next.is_terminal() {
            return Ok(Applied {
                state: next,
                logged: None,
            });
        }
        let rec = self.calls.remove(pos);
        let entry = LogEntry {
            account: rec.account,
            call: rec.info.id,
            conversation: rec.info.conversation.0,
            peer: rec.info.peer,
            direction: rec.info.direction,
            kind: rec.info.kind,
            outcome: match next {
                CallState::Ended(r) => LogOutcome::Ended(r),
                _ => LogOutcome::Missed,
            },
            net_block: rec.net_block,
            started_ms: rec.started_ms,
            duration_ms: rec.active_ms.map_or(0, |a| (now_ms - a).max(0)),
            seen: next != CallState::Missed,
        };
        self.push_log(entry.clone());
        Ok(Applied {
            state: next,
            logged: Some(entry),
        })
    }

    /// Writes a line for a call that never existed (a start the policy refused).
    pub fn log_refused(&mut self, entry: LogEntry) {
        self.push_log(entry);
    }

    fn push_log(&mut self, entry: LogEntry) {
        self.log.push_front(entry);
        self.log.truncate(MAX_LOG);
    }

    /// The missed calls of `account` (`""`: every account) were looked at.
    pub fn mark_seen(&mut self, account: &str) {
        for e in &mut self.log {
            if account.is_empty() || e.account == account {
                e.seen = true;
            }
        }
    }

    /// Remembers a hint. A newer hint of the same conversation replaces the older one.
    pub fn add_notice(&mut self, account: &str, notice: &CallNotice, now_ms: i64) {
        self.notices
            .retain(|n| !(n.account == account && n.conversation == notice.conversation.0));
        self.notices.push_front(NoticeRow {
            account: account.to_string(),
            conversation: notice.conversation.0.clone(),
            kind: notice.kind,
            peer: notice.peer.clone(),
            what: notice.what,
            at_ms: now_ms,
        });
        self.notices.truncate(MAX_NOTICES);
    }

    /// Forgets the log lines of one account (it was removed).
    pub fn drop_log(&mut self, account: &str) {
        self.log.retain(|e| e.account != account);
    }

    /// Forgets the hints of one account (it was removed).
    pub fn drop_notices(&mut self, account: &str) {
        self.notices.retain(|n| n.account != account);
    }

    /// The hints, newest first.
    #[must_use]
    pub fn notices(&self) -> &VecDeque<NoticeRow> {
        &self.notices
    }

    /// Forgets the log and the hints (the panic lock and sign-out do).
    pub fn clear_log(&mut self) {
        self.log.clear();
        self.notices.clear();
    }

    /// The calls of one account (for sign-out and block).
    #[must_use]
    pub fn of_account(&self, account: &str) -> Vec<CallId> {
        self.calls
            .iter()
            .filter(|r| r.account == account)
            .map(|r| r.info.id.clone())
            .collect()
    }
}

/// What [`CallBook::apply`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub state: CallState,
    /// The log line, when the call ended.
    pub logged: Option<LogEntry>,
}

/// Why [`CallBook::apply`] did nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyError {
    Unknown,
    Invalid(InvalidTransition),
}

/// The input a media-process refusal stands for.
#[must_use]
pub fn block_of(reason: Block) -> CallInput {
    CallInput::Blocked(reason)
}

// ---- what the interface reads ----

/// A call as the interface shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallRow {
    pub account: String,
    pub call: String,
    pub conversation: String,
    pub peer: String,
    pub direction: CallDirection,
    pub kind: CallKind,
    pub state: CallState,
    /// The level that was negotiated; the lock of the call shows this and nothing else.
    pub security: CallSecurity,
    pub group: bool,
    /// Whether the media goes straight to the peer (the peer sees this device's address).
    pub direct_path: bool,
    /// What the peer sees: this device's address (`Direct`) or the relay's (`Relayed`). The lock of
    /// the call and the notice "the other side sees your address" read this.
    pub route: CallRoute,
    /// "Hide my IP address" is in force for this call.
    pub hide_ip: bool,
    pub muted: bool,
    pub video_on: bool,
    pub peers: Vec<CallPeer>,
    pub started_ms: i64,
    /// When media first flowed (0 before); the interface counts the time from it.
    pub active_ms: i64,
    pub quality: CallQuality,
    pub rtt_ms: Option<u32>,
    /// The rules for notifications held the ring back (no window, no sound).
    pub silent: bool,
    /// The screen is shared (live).
    pub sharing: bool,
    /// Waiting for the person's choice in the system's dialog.
    pub share_asking: bool,
    /// Text key of why sharing did not start or stopped (`""`: none).
    pub screen_note: &'static str,
}

/// What the organisation's policy and the person's choices say about calls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallsRules {
    pub calls_allowed: bool,
    pub video_allowed: bool,
    pub screen_share_allowed: bool,
    pub prefs: super::callprefs::CallPrefs,
}

impl Default for CallsRules {
    fn default() -> Self {
        Self {
            calls_allowed: true,
            video_allowed: true,
            screen_share_allowed: true,
            prefs: super::callprefs::CallPrefs::default(),
        }
    }
}

/// What the interface reads about calls.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallsView {
    /// Changes with every change of `calls` and `log`.
    pub revision: i32,
    pub calls: Vec<CallRow>,
    /// Newest first.
    pub log: Vec<LogEntry>,
    pub rules: CallsRules,
    /// The lock screen is on: names and conversations are blanked.
    pub locked: bool,
    /// The label, colour and abbreviation of each account that has a call or a log line.
    pub accounts: std::collections::BTreeMap<String, (String, String, String)>,
    /// Hints about calls on services where this program cannot take part, newest first.
    pub notices: Vec<NoticeRow>,
}

impl From<&Record> for CallRow {
    fn from(r: &Record) -> Self {
        Self {
            account: r.account.clone(),
            call: r.info.id.0.clone(),
            conversation: r.info.conversation.0.clone(),
            peer: r.info.peer.clone(),
            direction: r.info.direction,
            kind: r.info.kind,
            state: r.state,
            security: r.security(),
            group: r.info.group,
            direct_path: r.route() == CallRoute::Direct,
            route: r.route(),
            hide_ip: r.hide_ip,
            muted: r.muted,
            video_on: r.video_on,
            peers: r.peers.clone(),
            started_ms: r.started_ms,
            active_ms: r.active_ms.unwrap_or(0),
            quality: r.quality,
            rtt_ms: r.rtt_ms,
            silent: r.silent,
            sharing: r.sharing,
            share_asking: r.share_asking,
            screen_note: r.screen_note,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_protocol::ConversationId;

    fn info(id: &str, direction: CallDirection, kind: CallKind) -> CallInfo {
        CallInfo {
            id: CallId(id.into()),
            conversation: ConversationId("c1".into()),
            direction,
            kind,
            peer: "Demo Bravo".into(),
            group: false,
            // What the backend hopes for is no negotiation.
            security: CallSecurity::EndToEnd,
        }
    }

    fn caps(audio: bool, video: bool) -> Capabilities {
        Capabilities {
            call_audio: audio,
            call_video: video,
            ..Capabilities::default()
        }
    }

    #[test]
    fn the_gate_asks_the_backend_first_and_then_the_policy() {
        let open = PolicyView::none();
        assert_eq!(
            gate(
                &caps(false, false),
                &open,
                &MediaMode::Synthetic,
                CallKind::Audio
            ),
            Err(Refusal::Unsupported)
        );
        assert_eq!(
            gate(
                &caps(true, false),
                &open,
                &MediaMode::Synthetic,
                CallKind::Video
            ),
            Err(Refusal::Unsupported)
        );
        assert_eq!(
            gate(
                &caps(true, false),
                &open,
                &MediaMode::Synthetic,
                CallKind::Audio
            ),
            Ok(())
        );
        assert_eq!(
            gate(
                &caps(true, true),
                &open,
                &MediaMode::Synthetic,
                CallKind::Video
            ),
            Ok(())
        );
        let policy = |text: &str| {
            let (l, _) = whinchat_policy::parse(&format!("policy_version = 1\n{text}")).unwrap();
            PolicyView::from(whinchat_policy::Policy::merge(
                &[("10-x.toml".into(), l)],
                Vec::new(),
                Vec::new(),
            ))
        };
        let no_calls = policy("calls = \"forbidden\"");
        assert_eq!(
            gate(
                &caps(true, true),
                &no_calls,
                &MediaMode::Synthetic,
                CallKind::Audio
            ),
            Err(Refusal::Policy)
        );
        let no_video = policy("call_video = \"forbidden\"");
        assert_eq!(
            gate(
                &caps(true, true),
                &no_video,
                &MediaMode::Synthetic,
                CallKind::Audio
            ),
            Ok(())
        );
        assert_eq!(
            gate(
                &caps(true, true),
                &no_video,
                &MediaMode::Synthetic,
                CallKind::Video
            ),
            Err(Refusal::Policy)
        );
        // A policy never makes up for a backend that cannot.
        assert_eq!(
            gate(
                &caps(false, false),
                &no_calls,
                &MediaMode::Synthetic,
                CallKind::Audio
            ),
            Err(Refusal::Unsupported)
        );
        assert_eq!(Refusal::Policy.reason(), Some(EndReason::PolicyBlocked));
        assert_eq!(Refusal::Unsupported.reason(), None);
    }

    #[test]
    fn without_an_engine_no_call_may_start_or_be_answered() {
        let open = PolicyView::none();
        assert_eq!(
            gate(&caps(true, true), &open, &MediaMode::Off, CallKind::Audio),
            Err(Refusal::NoEngine)
        );
        assert_eq!(
            gate(
                &caps(true, true),
                &open,
                &MediaMode::Synthetic,
                CallKind::Audio
            ),
            Ok(())
        );
        // A backend without calls stays "unsupported", whatever the engine.
        assert_eq!(
            gate(&caps(false, false), &open, &MediaMode::Off, CallKind::Audio),
            Err(Refusal::Unsupported)
        );
    }

    #[test]
    fn the_synthetic_engine_is_only_for_the_demo() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(MediaMode::for_run(true, None), MediaMode::Synthetic);
        assert_eq!(
            MediaMode::for_run(true, Some(exe.clone())),
            MediaMode::Synthetic
        );
        assert_eq!(MediaMode::for_run(false, None), MediaMode::Off);
        assert_eq!(
            MediaMode::for_run(false, Some("/nonexistent/whinchat-media".into())),
            MediaMode::Off
        );
        assert_eq!(
            MediaMode::for_run(false, Some(exe.clone())),
            MediaMode::Process(exe)
        );
        assert!(!MediaMode::Off.has_engine());
    }

    #[test]
    fn a_call_runs_through_the_book_and_lands_in_the_log() {
        let mut b = CallBook::default();
        let id = CallId("k1".into());
        b.insert(
            "a",
            info("k1", CallDirection::Outgoing, CallKind::Audio),
            1_000,
        )
        .unwrap();
        assert_eq!(b.get("a", &id).unwrap().state, CallState::Calling);
        // The backend's hope is not what is shown.
        assert_eq!(b.get("a", &id).unwrap().security(), CallSecurity::None);
        for (input, at, want) in [
            (
                CallInput::Remote(whinchat_protocol::RemoteEvent::Accepted),
                2_000,
                CallState::Connecting,
            ),
            (CallInput::MediaUp, 3_000, CallState::Active),
            (CallInput::MediaLost, 5_000, CallState::Reconnecting),
            (CallInput::MediaUp, 6_000, CallState::Active),
        ] {
            assert_eq!(b.apply("a", &id, input, at).unwrap().state, want);
        }
        assert!(b.log().is_empty());
        let done = b.apply("a", &id, CallInput::Hangup, 13_000).unwrap();
        assert_eq!(done.state, CallState::Ended(EndReason::Hangup));
        let entry = done.logged.unwrap();
        assert_eq!(entry.outcome, LogOutcome::Ended(EndReason::Hangup));
        // Active since 3 s, ended at 13 s.
        assert_eq!((entry.started_ms, entry.duration_ms), (1_000, 10_000));
        assert!(b.calls().is_empty());
        assert_eq!(b.log().len(), 1);
        // It is gone: another input finds nothing.
        assert_eq!(
            b.apply("a", &id, CallInput::Hangup, 14_000),
            Err(ApplyError::Unknown)
        );
    }

    #[test]
    fn an_unanswered_incoming_call_is_logged_as_missed() {
        let mut b = CallBook::default();
        let id = CallId("k2".into());
        b.insert(
            "a",
            info("k2", CallDirection::Incoming, CallKind::Video),
            10,
        )
        .unwrap();
        assert_eq!(
            b.apply("a", &id, CallInput::Hangup, 20),
            Err(ApplyError::Invalid(InvalidTransition {
                from: CallState::Ringing,
                input: CallInput::Hangup
            })),
            "a ringing call is declined, not hung up"
        );
        let done = b.apply("a", &id, CallInput::TimedOut, 45_010).unwrap();
        assert_eq!(done.state, CallState::Missed);
        let e = done.logged.unwrap();
        assert_eq!((e.outcome, e.duration_ms), (LogOutcome::Missed, 0));
        assert_eq!(
            (e.direction, e.kind),
            (CallDirection::Incoming, CallKind::Video)
        );
    }

    #[test]
    fn the_book_is_bounded_and_refuses_a_second_call_with_the_same_id() {
        let mut b = CallBook::default();
        b.insert("a", info("k", CallDirection::Outgoing, CallKind::Audio), 0)
            .unwrap();
        assert_eq!(
            b.insert("a", info("k", CallDirection::Outgoing, CallKind::Audio), 0),
            Err(BookError::Duplicate)
        );
        // The same id of another account is another call.
        b.insert("b", info("k", CallDirection::Outgoing, CallKind::Audio), 0)
            .unwrap();
        for i in 0..MAX_CALLS - 2 {
            b.insert(
                "a",
                info(&format!("x{i}"), CallDirection::Incoming, CallKind::Audio),
                0,
            )
            .unwrap();
        }
        assert_eq!(
            b.insert(
                "a",
                info("over", CallDirection::Incoming, CallKind::Audio),
                0
            ),
            Err(BookError::TooMany)
        );
    }

    #[test]
    fn the_log_keeps_the_newest_and_is_bounded() {
        let mut b = CallBook::default();
        for i in 0..MAX_LOG + 20 {
            let id = format!("k{i}");
            b.insert("a", info(&id, CallDirection::Incoming, CallKind::Audio), 0)
                .unwrap();
            b.apply("a", &CallId(id), CallInput::Decline, 1).unwrap();
        }
        assert_eq!(b.log().len(), MAX_LOG);
        assert_eq!(b.log()[0].call.0, format!("k{}", MAX_LOG + 19));
        b.clear_log();
        assert!(b.log().is_empty());
    }

    #[test]
    fn what_the_backend_expects_is_not_what_the_call_shows() {
        let mut b = CallBook::default();
        let id = CallId("k".into());
        b.insert("a", info("k", CallDirection::Outgoing, CallKind::Audio), 0)
            .unwrap();
        let r = b.get_mut("a", &id).unwrap();
        r.transport = CallSecurity::TransportOnly;
        assert_eq!(r.security(), CallSecurity::TransportOnly);
        r.backend = CallSecurity::EndToEnd;
        assert_eq!(CallRow::from(&*r).security, CallSecurity::EndToEnd);
    }

    fn stats(received: u64, lost: u64, rtt: Option<u32>) -> MediaStats {
        MediaStats {
            audio_frames_received: received,
            packets_lost: lost,
            rtt_ms: rtt,
            ..MediaStats::default()
        }
    }

    #[test]
    fn the_quality_follows_the_round_trip_time_and_the_loss() {
        // Nothing measured says nothing.
        assert_eq!(quality_of(&stats(0, 0, None)), CallQuality::Unknown);
        assert_eq!(quality_of(&stats(500, 0, Some(40))), CallQuality::Good);
        assert_eq!(quality_of(&stats(500, 0, Some(149))), CallQuality::Good);
        assert_eq!(quality_of(&stats(500, 0, Some(150))), CallQuality::Fair);
        assert_eq!(quality_of(&stats(500, 0, Some(399))), CallQuality::Fair);
        assert_eq!(quality_of(&stats(500, 0, Some(400))), CallQuality::Poor);
        // Loss: 2 % is fair, 8 % is poor (a hundred packets seen in all).
        assert_eq!(quality_of(&stats(99, 1, Some(20))), CallQuality::Good);
        assert_eq!(quality_of(&stats(98, 2, Some(20))), CallQuality::Fair);
        assert_eq!(quality_of(&stats(92, 8, Some(20))), CallQuality::Poor);
        // Loss without a round trip time still counts; huge numbers do not overflow.
        assert_eq!(quality_of(&stats(10, 10, None)), CallQuality::Poor);
        let _ = quality_of(&stats(u64::MAX, u64::MAX, None));
    }

    #[test]
    fn marking_as_seen_takes_one_account_or_all() {
        let entry = |account: &str, call: &str| LogEntry {
            account: account.into(),
            call: CallId(call.into()),
            conversation: "c1".into(),
            peer: "Demo Bravo".into(),
            direction: CallDirection::Incoming,
            kind: CallKind::Audio,
            outcome: LogOutcome::Missed,
            started_ms: 0,
            duration_ms: 0,
            seen: false,
            net_block: None,
        };
        let mut book = CallBook::default();
        book.log_refused(entry("corp:a", "1"));
        book.log_refused(entry("corp:b", "2"));
        book.mark_seen("corp:b");
        let seen: Vec<_> = book
            .log()
            .iter()
            .map(|e| (e.call.0.clone(), e.seen))
            .collect();
        assert_eq!(
            seen,
            vec![("2".to_string(), true), ("1".to_string(), false)]
        );
        book.mark_seen("");
        assert!(book.log().iter().all(|e| e.seen));
    }
}
