//! Data sheet and privacy settings: which data goes to which host, and what
//! the person switched off.

use std::collections::BTreeSet;

/// Stable keys of features that can be switched off per account. A backend
/// uses these where they apply and may add its own (lower case, `-` or `_`).
pub mod feature {
    pub const LINK_PREVIEWS: &str = "link-previews";
    pub const GIFS: &str = "gifs";
    pub const EXTERNAL_IMAGES: &str = "external-images";
    pub const READ_RECEIPTS: &str = "read-receipts";
    pub const TYPING: &str = "typing";
    pub const PRESENCE: &str = "presence";
    pub const CALENDAR: &str = "calendar";
    /// Mirroring calendar entries between accounts (a local feature that
    /// reads one calendar and writes another).
    pub const CALENDAR_SYNC: &str = "calendar-sync";
    pub const ATTACHMENTS: &str = "attachments";
    pub const REACTIONS: &str = "reactions";
    /// Editing and deleting sent messages.
    pub const EDIT: &str = "edit";
    /// Voice and video calls (signalling and the STUN/TURN servers a service announces).
    pub const CALLS: &str = "calls";
}

/// What kind of data a connection carries.
#[derive(
    serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[non_exhaustive]
pub enum DataCategory {
    /// Sign-in, tokens, account name.
    Account,
    /// Message texts.
    Messages,
    /// Names, addresses, profile pictures.
    Contacts,
    /// Availability, typing, read state.
    Presence,
    /// Attachments and images.
    Files,
    /// Calendar and meetings.
    Calendar,
    /// Technical data: IP address, version, timing.
    Metadata,
}

/// One feature and the data it sends.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DataFlow {
    /// Stable key of the feature, see [`feature`]; the interface looks its
    /// text up as `feature-<key>`.
    pub feature: String,
    /// Hosts it contacts; `*.example.com` stands for any subdomain.
    pub hosts: Vec<String>,
    pub categories: Vec<DataCategory>,
    /// The host belongs to a party other than the service provider (a GIF
    /// service, a link preview proxy).
    pub third_party: bool,
    /// The person can switch the feature off.
    pub optional: bool,
}

/// Every host a backend may contact, by feature. The backend contacts no
/// host that is not in here (a CI test checks this).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DataSheet {
    /// The backend's `id()`.
    pub backend: String,
    pub flows: Vec<DataFlow>,
}

impl DataSheet {
    /// Whether `host` matches a host or `*.` pattern of the sheet.
    #[must_use]
    pub fn lists(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        self.flows.iter().flat_map(|f| &f.hosts).any(|h| {
            let h = h.to_ascii_lowercase();
            match h.strip_prefix("*.") {
                Some(rest) => host.strip_suffix(rest).is_some_and(|p| p.ends_with('.')),
                None => host == h,
            }
        })
    }
}

/// What the person allows, per account. The default allows everything.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PrivacySettings {
    /// Tell others that their messages were read.
    pub read_receipts: bool,
    /// Tell others that the person is typing.
    pub typing_indicator: bool,
    /// Features switched off, by [`feature`] key. A backend does not contact
    /// the hosts of a disabled feature.
    pub disabled_features: BTreeSet<String>,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self {
            read_receipts: true,
            typing_indicator: true,
            disabled_features: BTreeSet::new(),
        }
    }
}

impl PrivacySettings {
    #[must_use]
    pub fn feature_enabled(&self, key: &str) -> bool {
        !self.disabled_features.contains(key)
    }
}

/// One outgoing connection, for the local log. Never holds content.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TrafficRecord {
    /// Milliseconds since the Unix epoch.
    pub time_ms: i64,
    pub host: String,
    /// The feature key that caused it.
    pub feature: String,
    pub category: DataCategory,
    pub bytes_out: u64,
    pub bytes_in: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sheet_matches_hosts_and_subdomains() {
        let sheet = DataSheet {
            backend: "t".into(),
            flows: vec![DataFlow {
                feature: "messages".into(),
                hosts: vec![
                    "chat.example.invalid".into(),
                    "*.cdn.example.invalid".into(),
                ],
                categories: vec![DataCategory::Messages],
                third_party: false,
                optional: false,
            }],
        };
        assert!(sheet.lists("Chat.Example.Invalid"));
        assert!(sheet.lists("a.cdn.example.invalid"));
        assert!(!sheet.lists("cdn.example.invalid"));
        assert!(!sheet.lists("evilcdn.example.invalid"));
        assert!(!sheet.lists("other.invalid"));
    }
}
