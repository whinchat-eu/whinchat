//! What the interface shows of a message and of the key list, as JSON for QML.

use serde_json::{Value, json};
use whinchat_pgp::engine::Signature;
use whinchat_pgp::keyring::Trust;

use super::{Entry, Pgp};

/// A message with an OpenPGP block, as the row shows it. The state is one of `pending`,
/// `done`, `locked`, `token`, `no-key`, `invalid`, `too-large`, `not-text` or `multiple`.
pub struct RowView {
    /// The text shown in place of the block (the plaintext when it could be read).
    pub text: String,
    /// `{state, hash, outside, signature, key, fingerprint, kind, wrong}` for the badge.
    pub json: String,
}

fn join(before: &str, middle: &str, after: &str) -> String {
    [before.trim(), middle, after.trim()]
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn plain_state(text: &str, state: &'static str) -> RowView {
    RowView {
        text: text.to_string(),
        json: json!({"state": state, "outside": false}).to_string(),
    }
}

fn signature_json(s: &Signature) -> Value {
    let mut v = serde_json::to_value(s).unwrap_or_else(|_| json!({"state": "none"}));
    // The interface needs only the state and who signed.
    if let Some(o) = v.as_object_mut() {
        o.entry("state").or_insert_with(|| json!(s.name()));
    }
    v
}

pub(super) fn build(before: &str, after: &str, hash: &str, entry: &Entry) -> RowView {
    let outside = !before.trim().is_empty() || !after.trim().is_empty();
    let (state, middle, extra): (&'static str, &str, Value) = match entry {
        Entry::Pending => ("pending", "", json!({})),
        Entry::Done {
            text,
            signature,
            key,
        } => (
            "done",
            text.as_str(),
            json!({"signature": signature_json(signature), "key": key}),
        ),
        Entry::Locked {
            fingerprint,
            kind,
            wrong,
        } => (
            "locked",
            "",
            json!({"fingerprint": fingerprint, "kind": kind.name(), "wrong": wrong}),
        ),
        Entry::NeedToken { fingerprint } => ("token", "", json!({"fingerprint": fingerprint})),
        Entry::NoKey => ("no-key", "", json!({})),
        Entry::Invalid => ("invalid", "", json!({})),
        Entry::TooLarge => ("too-large", "", json!({})),
        Entry::NotText => ("not-text", "", json!({})),
    };
    let mut j = json!({"state": state, "hash": hash, "outside": outside});
    if let (Some(o), Some(e)) = (j.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            o.insert(k.clone(), v.clone());
        }
    }
    RowView {
        text: join(before, middle, after),
        json: j.to_string(),
    }
}

impl Pgp {
    /// Whether the last messages of a conversation were all encrypted (and could be
    /// read): the conversation-level hint of the header. `texts` are the newest
    /// messages without their own deletions, from others and from the person.
    pub fn all_encrypted(&self, texts: &[&str]) -> bool {
        if !self.enabled() || texts.is_empty() {
            return false;
        }
        let g = self.lock();
        texts.iter().all(|t| {
            let blocks = whinchat_pgp::armor::find(t);
            let [b] = blocks.as_slice() else {
                return false;
            };
            let whinchat_pgp::armor::Armor::Text(a) = &b.armor else {
                return false;
            };
            matches!(g.overlay.get(&super::hash_of(a)), Some(Entry::Done { .. }))
                && t[..b.range.start].trim().is_empty()
                && t[b.range.end..].trim().is_empty()
        })
    }

    /// Everything the settings page, the composer toggle and the dialogs show. `convs` are
    /// the conversations on screen (the shown one and the second pane), each with whether
    /// its newest messages were all encrypted.
    pub fn view_json(&self, convs: &[(String, bool)]) -> String {
        let now = self.now();
        let g = self.lock();
        let cfg = &g.file.config;
        let contacts = g.file.ring.contacts(now);
        let own = g.file.ring.own_keys(now);
        let pending = g.file.ring.pending(now);
        let mut shown = serde_json::Map::new();
        for (key, hint) in convs {
            let settings = g.file.conv.get(key).cloned().unwrap_or_default();
            let recipients: Vec<Value> = settings
                .recipients
                .iter()
                .map(|fp| {
                    let c = contacts.iter().find(|c| c.key.fingerprint == *fp);
                    json!({
                        "fingerprint": fp,
                        "known": c.is_some(),
                        "state": c.map_or("unknown", |c| match c.key.state {
                            whinchat_pgp::keys::KeyState::Valid => "valid",
                            whinchat_pgp::keys::KeyState::Expired => "expired",
                            whinchat_pgp::keys::KeyState::Revoked => "revoked",
                            whinchat_pgp::keys::KeyState::Invalid => "invalid",
                        }),
                        "verified": c.is_some_and(|c| c.trust == Trust::Verified),
                        "changePending": c.is_some_and(|c| c.change_pending),
                        "userId": c.and_then(|c| c.key.user_ids.first().cloned()).unwrap_or_default(),
                    })
                })
                .collect();
            shown.insert(
                key.clone(),
                json!({
                    "enabled": settings.enabled,
                    "sign": settings.sign.unwrap_or(cfg.sign),
                    // What the person set for this conversation (`null`: follows the default).
                    "sign_override": settings.sign,
                    "recipients": recipients,
                    "hint": hint,
                }),
            );
        }
        json!({
            "enabled": self.enabled(),
            "locked": g.locked,
            "status": g.status.name(),
            "config": {
                "keyserverEnabled": cfg.keyserver_enabled,
                "keyserverUrl": cfg.keyserver_url,
                "keyserverKind": cfg.keyserver_kind,
                "wkdEnabled": cfg.wkd_enabled,
                "agentLoopback": cfg.agent_loopback,
                "sign": cfg.sign,
                "ownKey": cfg.own_key,
            },
            "contacts": contacts,
            "own": own,
            "pending": pending,
            "notice": g.notice,
            "prompt": g.prompt,
            "busy": g.busy,
            "convs": shown,
        })
        .to_string()
    }

    /// The rows of the data sheet of the application.
    pub fn sheet_rows(&self) -> Vec<crate::core::rows::SheetRow> {
        let g = self.lock();
        let cfg = &g.file.config;
        let keyserver = whinchat_pgp::discovery::ServerBase::parse(&cfg.keyserver_url)
            .map_or_else(|_| String::new(), |b| b.host().to_string());
        let mut rows = vec![crate::core::rows::SheetRow {
            feature: super::FEATURE_WKD.into(),
            // The host depends on the address the person asks for.
            hosts: "openpgpkey.<domain>, <domain>".into(),
            categories: crate::core::traffic::category_name(
                whinchat_protocol::DataCategory::Contacts,
            )
            .to_string(),
            third_party: true,
            optional: true,
            enabled: cfg.enabled && cfg.wkd_enabled,
            note: "",
        }];
        if !keyserver.is_empty() {
            rows.push(crate::core::rows::SheetRow {
                feature: super::FEATURE_KEYSERVER.into(),
                hosts: keyserver,
                categories: crate::core::traffic::category_name(
                    whinchat_protocol::DataCategory::Contacts,
                )
                .to_string(),
                third_party: true,
                optional: true,
                enabled: cfg.enabled && cfg.keyserver_enabled,
                note: "",
            });
        }
        rows
    }
}
