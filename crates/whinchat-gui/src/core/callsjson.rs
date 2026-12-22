//! The calls as JSON for the interface (`docs/gui-contract.md`, singleton `Calls`).

use serde_json::{Value, json};
use whinchat_protocol::{CallDirection, CallKind, CallSecurity, CallState, EndReason};

use super::calls::{CallRoute, CallRow, CallsView, LogEntry, LogOutcome, NoticeRow};

#[must_use]
pub fn kind_name(k: CallKind) -> &'static str {
    match k {
        CallKind::Video => "video",
        _ => "audio",
    }
}

#[must_use]
pub fn security_name(s: CallSecurity) -> &'static str {
    match s {
        CallSecurity::EndToEnd => "e2e",
        CallSecurity::TransportOnly => "transport",
        _ => "none",
    }
}

/// The word the interface turns into a text (`call-end-<word>`).
#[must_use]
pub fn reason_name(r: EndReason) -> &'static str {
    use whinchat_protocol::CallError;
    match r {
        EndReason::Hangup => "hangup",
        EndReason::Declined => "declined",
        EndReason::Busy => "busy",
        EndReason::Timeout => "timeout",
        EndReason::PolicyBlocked => "policy",
        EndReason::PrivacyBlocked => "privacy",
        EndReason::NetworkBlocked => "network",
        EndReason::Failed(CallError::Signaling) => "failed-signaling",
        EndReason::Failed(CallError::Media) => "failed-media",
        EndReason::Failed(CallError::Ice) => "failed-ice",
        EndReason::Failed(CallError::Dtls) => "failed-dtls",
        EndReason::Failed(CallError::Device) => "failed-device",
        _ => "failed",
    }
}

fn state_name(s: CallState) -> &'static str {
    match s {
        CallState::Ringing => "ringing",
        CallState::Calling => "calling",
        CallState::Connecting => "connecting",
        CallState::Active => "active",
        CallState::Reconnecting => "reconnecting",
        CallState::Missed => "missed",
        _ => "ended",
    }
}

fn direction_name(d: CallDirection) -> &'static str {
    match d {
        CallDirection::Incoming => "incoming",
        _ => "outgoing",
    }
}

fn row(r: &CallRow) -> Value {
    // `connection`: what the other side can see of this computer. Unknown until the route is made.
    let connection = match r.route {
        CallRoute::Direct => "direct",
        CallRoute::Relayed => "relayed",
        CallRoute::Unknown => "unknown",
    };
    json!({
        "account": r.account,
        "call": r.call,
        "conversation": r.conversation,
        "peer": r.peer,
        "direction": direction_name(r.direction),
        "kind": kind_name(r.kind),
        "state": state_name(r.state),
        "security": security_name(r.security),
        "group": r.group,
        "connection": connection,
        "hideIp": r.hide_ip,
        "muted": r.muted,
        "videoOn": r.video_on,
        "sharing": r.sharing,
        "sharingAsking": r.share_asking,
        "screenNote": r.screen_note,
        "silent": r.silent,
        "quality": r.quality.name(),
        "rttMs": r.rtt_ms,
        "startedMs": r.started_ms,
        "activeMs": r.active_ms,
        "peers": r.peers.iter().map(|p| json!({"id": p.id, "name": p.name})).collect::<Vec<_>>(),
    })
}

fn entry(e: &LogEntry) -> Value {
    let (outcome, reason) = match e.outcome {
        LogOutcome::Missed => ("missed", ""),
        LogOutcome::Ended(r) => ("ended", reason_name(r)),
    };
    json!({
        "account": e.account,
        "call": e.call.0,
        "conversation": e.conversation,
        "peer": e.peer,
        "direction": direction_name(e.direction),
        "kind": kind_name(e.kind),
        "outcome": outcome,
        "reason": reason,
        // The text key of the network rule that stopped the call (`call-net-*`), `""` for none.
        "netBlock": e.net_block.map_or("", super::calls::NetBlock::text_key),
        "startedMs": e.started_ms,
        "durationMs": e.duration_ms,
        "seen": e.seen,
    })
}

fn notice(n: &NoticeRow) -> Value {
    use whinchat_protocol::NoticeKind;
    json!({
        "account": n.account,
        "conversation": n.conversation,
        "kind": kind_name(n.kind),
        "peer": n.peer,
        "what": match n.what {
            NoticeKind::Ringing => "ringing",
            NoticeKind::InProgress => "in-progress",
            NoticeKind::Ended => "ended",
            _ => "missed",
        },
        "atMs": n.at_ms,
    })
}

impl CallsView {
    /// The calls that exist, as a JSON array.
    #[must_use]
    pub fn calls_json(&self) -> String {
        Value::Array(self.calls.iter().map(row).collect()).to_string()
    }

    /// The log, newest first, as a JSON array.
    #[must_use]
    pub fn log_json(&self) -> String {
        Value::Array(self.log.iter().map(entry).collect()).to_string()
    }

    /// The hints about calls this program cannot join, newest first, as a JSON array.
    #[must_use]
    pub fn notices_json(&self) -> String {
        Value::Array(self.notices.iter().map(notice).collect()).to_string()
    }

    /// The accounts the calls and the log refer to: `{id: {name, color, abbr}}`.
    #[must_use]
    pub fn accounts_json(&self) -> String {
        let m: serde_json::Map<String, Value> = self
            .accounts
            .iter()
            .map(|(k, (name, color, abbr))| {
                (
                    k.clone(),
                    json!({"name": name, "color": color, "abbr": abbr}),
                )
            })
            .collect();
        Value::Object(m).to_string()
    }

    /// What the policy allows and the person chose.
    #[must_use]
    pub fn rules_json(&self) -> String {
        let r = &self.rules;
        json!({
            "locked": self.locked,
            "callsAllowed": r.calls_allowed,
            "videoAllowed": r.calls_allowed && r.video_allowed,
            "screenShareAllowed": r.calls_allowed && r.video_allowed && r.screen_share_allowed,
            "prefs": {
                "ringSound": r.prefs.ring_sound,
                "ringVolume": r.prefs.ring_volume,
                "notify": r.prefs.notify,
            },
        })
        .to_string()
    }

    /// How many incoming calls ring out loud, how many are held back, how many missed calls
    /// nobody has looked at.
    #[must_use]
    pub fn counts(&self) -> (i32, i32, i32) {
        let n = |it: usize| i32::try_from(it).unwrap_or(i32::MAX);
        let ringing = |silent: bool| {
            self.calls
                .iter()
                .filter(|c| c.state == CallState::Ringing && c.silent == silent)
                .count()
        };
        let missed = self
            .log
            .iter()
            .filter(|e| e.outcome == LogOutcome::Missed && !e.seen)
            .count();
        (n(ringing(false)), n(ringing(true)), n(missed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::calls::{CallQuality, CallsRules};
    use whinchat_protocol::{CallError, CallId};

    fn call(state: CallState) -> CallRow {
        CallRow {
            account: "a".into(),
            call: "k".into(),
            conversation: "c".into(),
            peer: "Demo Bravo".into(),
            direction: CallDirection::Incoming,
            kind: CallKind::Video,
            state,
            security: CallSecurity::TransportOnly,
            group: false,
            direct_path: false,
            route: CallRoute::Relayed,
            hide_ip: true,
            muted: false,
            video_on: true,
            peers: Vec::new(),
            started_ms: 5,
            active_ms: 0,
            quality: CallQuality::Good,
            rtt_ms: Some(40),
            silent: false,
            sharing: false,
            share_asking: false,
            screen_note: "",
        }
    }

    #[test]
    fn a_call_row_names_what_the_interface_shows() {
        let v = CallsView {
            calls: vec![call(CallState::Ringing)],
            ..CallsView::default()
        };
        let j: Value = serde_json::from_str(&v.calls_json()).unwrap();
        let c = &j[0];
        assert_eq!(c["state"], "ringing");
        assert_eq!(c["security"], "transport");
        assert_eq!(c["connection"], "relayed");
        assert_eq!(c["quality"], "good");
        assert_eq!(c["kind"], "video");
        assert_eq!(c["rttMs"], 40);
    }

    #[test]
    fn the_counts_separate_loud_silent_and_unseen() {
        let mut quiet = call(CallState::Ringing);
        quiet.silent = true;
        let missed = |seen| LogEntry {
            account: "a".into(),
            call: CallId("m".into()),
            conversation: "c".into(),
            peer: "x".into(),
            direction: CallDirection::Incoming,
            kind: CallKind::Audio,
            outcome: LogOutcome::Missed,
            started_ms: 1,
            duration_ms: 0,
            seen,
            net_block: None,
        };
        let v = CallsView {
            calls: vec![call(CallState::Ringing), quiet, call(CallState::Active)],
            log: vec![missed(false), missed(true)],
            ..CallsView::default()
        };
        assert_eq!(v.counts(), (1, 1, 1));
    }

    #[test]
    fn a_forbidden_call_takes_video_and_sharing_with_it() {
        let mut v = CallsView {
            rules: CallsRules {
                calls_allowed: false,
                ..CallsRules::default()
            },
            ..CallsView::default()
        };
        let j: Value = serde_json::from_str(&v.rules_json()).unwrap();
        assert_eq!(j["callsAllowed"], false);
        assert_eq!(j["videoAllowed"], false);
        assert_eq!(j["screenShareAllowed"], false);
        v.rules = CallsRules {
            video_allowed: false,
            ..CallsRules::default()
        };
        let j: Value = serde_json::from_str(&v.rules_json()).unwrap();
        assert_eq!(
            (
                j["callsAllowed"].as_bool(),
                j["screenShareAllowed"].as_bool()
            ),
            (Some(true), Some(false))
        );
    }

    #[test]
    fn every_end_reason_has_its_own_word() {
        let all = [
            EndReason::Hangup,
            EndReason::Declined,
            EndReason::Busy,
            EndReason::Timeout,
            EndReason::PolicyBlocked,
            EndReason::PrivacyBlocked,
            EndReason::NetworkBlocked,
            EndReason::Failed(CallError::Signaling),
            EndReason::Failed(CallError::Media),
            EndReason::Failed(CallError::Ice),
            EndReason::Failed(CallError::Dtls),
            EndReason::Failed(CallError::Device),
            EndReason::Failed(CallError::Internal),
        ];
        let words: std::collections::BTreeSet<_> = all.iter().map(|r| reason_name(*r)).collect();
        // Internal falls under the plain "failed".
        assert_eq!(words.len(), all.len());
    }
}
