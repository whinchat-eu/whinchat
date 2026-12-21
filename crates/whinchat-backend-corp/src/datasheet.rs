// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The data sheet of this backend: which feature talks to which hosts and
//! what it sends there.
//!
//! The sheet is derived from the hosts this crate can contact, which the
//! allowlists of [`crate::auth::token_hosts`] decide (token requests and
//! redirects) plus the GIF and sticker hosts of [`crate::api::emoticons`].
//! A test keeps both in step: every host those checks accept is in the
//! sheet, and every host in the sheet is accepted by them. At run time
//! [`crate::security::Guard`] refuses a connection to a host that
//! [`DataSheet::lists`] rejects, so no code path reaches a host that is not
//! in here.
//!
//! The flows overlap where one host serves several features (the Teams
//! front door carries messages, directory lookups and read markers); a
//! connection is then named after the most specific entry, see [`flow_of`].
//!
//! # What a host cannot tell apart
//!
//! The sheet knows hosts, not paths, and on equal specificity the flow
//! listed first wins. So some features share a host with a flow that is not
//! optional, and the guard's host check does not stop them when they are
//! switched off; the code that sends the data asks the switch itself:
//!
//! - Link previews: `*.asyncgw.teams.microsoft.com` also serves the files
//!   (`/v1/objects`), which come first, so the preview proxy is named
//!   `attachments`. [`crate::api::url_preview::fetch`] checks the switch.
//! - Presence on a personal account: `teams.live.com` carries its messages,
//!   contacts and presence (`/ups`); the first flow, the messages, names it.
//!   [`crate::api::presence`] checks the switch before each request. A work
//!   account's presence has its own host, which the guard stops.
//! - Typing indicators and read receipts go to the chat service hosts the
//!   messages use; the messages name them. The switches are asked where the
//!   markers are sent ([`crate::security::Guard::sends_typing`],
//!   [`crate::security::Guard::sends_read_receipts`]).
//! - Reactions, editing and deleting go to the same chat service hosts
//!   (`reactions`, `edit`); the trait's actions ask the switch before any
//!   request ([`crate::trait_actions`]). Quotes, mentions and the people
//!   search for mentions use the hosts of the messages and the contacts.
//! - GIFs and stickers have a host of their own, which the guard stops; the
//!   download asks as well ([`crate::api::emoticons::fun_media_file`]).
//! - External images have no flow: pictures of other hosts are not loaded
//!   at all, whatever the switch says (fail closed).
//! - Calendar: `graph.microsoft.com` is also the contacts' host, which comes
//!   first, so a connection to it is named `contacts`. The calendar code
//!   asks its switches ([`feature::CALENDAR`], and
//!   [`feature::CALENDAR_SYNC`] for events that mirror another account's).
//! - `sharepoint.com` is listed under the attachments, as the organization's
//!   own; any tenant can register a name under it, so it is not a promise
//!   that the host is the person's own organization. The names are per
//!   tenant (`contoso.sharepoint.com`, `contoso-my.sharepoint.com`), so the
//!   sheet can only name the domain. Attachments on any other host are
//!   refused ([`crate::attachments`], `Refusal::NotAttachmentHost`).
//!
//! # Attachments
//!
//! One flow, `attachments` ([`feature::ATTACHMENTS`]), names every host a
//! file goes to or comes from: the media store (`*.asm.skype.com`, the
//! `asyncgw` gateway and the public CDN) for pictures and previews,
//! `OneDrive` and `SharePoint` (`*.sharepoint.com`, `*.1drv.com`,
//! `*.svc.ms`) for files. It is optional: with the switch off the guard
//! refuses these hosts, so no attachment, preview or inline picture moves.
//! It is not third-party: the hosts are the service provider's. (A GIF
//! service is the only third party of the sheet.) Graph itself
//! (`graph.microsoft.com`), which carries the file calls (`/me/drive`,
//! `/shares`), belongs to the contacts flow; the code that sends or fetches
//! a file asks the switch itself ([`crate::attachments`]).

use whinchat_protocol::privacy::feature;
use whinchat_protocol::{DataCategory, DataFlow, DataSheet};

/// The backend's `id()`.
pub const BACKEND: &str = "corp";

/// Stable keys of the flows that are not one of [`feature`]'s.
pub mod flow {
    pub const ACCOUNT: &str = "account";
    pub const MESSAGES: &str = "messages";
    pub const CONTACTS: &str = "contacts";
    pub const METADATA: &str = "metadata";
}

/// A domain and all its subdomains, as the sheet spells it.
fn domain(d: &str) -> [String; 2] {
    [d.to_string(), format!("*.{d}")]
}

fn hosts(exact: &[&str], domains: &[&str]) -> Vec<String> {
    exact
        .iter()
        .map(|h| (*h).to_string())
        .chain(domains.iter().flat_map(|d| domain(d)))
        .collect()
}

fn flow(
    key: &str,
    hosts: Vec<String>,
    categories: &[DataCategory],
    third_party: bool,
    optional: bool,
) -> DataFlow {
    DataFlow {
        feature: key.to_string(),
        hosts,
        categories: categories.to_vec(),
        third_party,
        optional,
    }
}

/// The chat service hosts that carry typing indicators and read markers:
/// the regional chat service and the front doors of work and personal
/// accounts, all under the same domains as the messages (so a connection
/// there is named after the messages, which come first).
fn chat_service_hosts() -> Vec<String> {
    hosts(&[], &["teams.microsoft.com", "teams.live.com"])
}

/// The data sheet of the corporate messaging backend.
#[must_use]
pub fn corp_sheet() -> DataSheet {
    use DataCategory::{Account, Contacts, Files, Messages, Metadata, Presence};
    DataSheet {
        backend: BACKEND.into(),
        flows: vec![
            flow(
                flow::ACCOUNT,
                hosts(
                    &[
                        "api.spaces.skype.com",
                        "ic3.teams.office.com",
                        "auth.fl.teams.microsoft.com",
                    ],
                    &["microsoftonline.com", "live.com"],
                ),
                &[Account, Metadata],
                false,
                false,
            ),
            flow(
                flow::MESSAGES,
                hosts(
                    &["communications.svc.cloud.microsoft", "edge.skype.com"],
                    &[
                        "teams.microsoft.com",
                        "teams.cloud.microsoft",
                        "teams.office.com",
                        "teams.internal.office.com",
                        "teams.core.microsoft",
                        "teams.live.com",
                        "skype.com",
                        "trouter.io",
                    ],
                ),
                &[Messages, Metadata],
                false,
                false,
            ),
            flow(
                flow::CONTACTS,
                hosts(
                    &[
                        "graph.microsoft.com",
                        "teams.microsoft.com",
                        "teams.live.com",
                    ],
                    &["substrate.office.com"],
                ),
                &[Contacts, Metadata],
                false,
                false,
            ),
            flow(
                feature::PRESENCE,
                hosts(&["presence.teams.microsoft.com", "teams.live.com"], &[]),
                &[Presence],
                false,
                true,
            ),
            flow(
                feature::TYPING,
                chat_service_hosts(),
                &[Presence],
                false,
                true,
            ),
            flow(
                feature::READ_RECEIPTS,
                chat_service_hosts(),
                &[Presence],
                false,
                true,
            ),
            // Reactions, edits and deletions go to the chat service like
            // messages do; the entries name them so the person can switch them
            // off, and the code that sends them asks the switch itself (see
            // the notes above).
            flow(
                feature::REACTIONS,
                chat_service_hosts(),
                &[Messages],
                false,
                true,
            ),
            flow(
                feature::EDIT,
                chat_service_hosts(),
                &[Messages],
                false,
                true,
            ),
            flow(
                feature::ATTACHMENTS,
                hosts(
                    &["teams.public.onecdn.static.microsoft"],
                    &[
                        "asm.skype.com",
                        "asyncgw.teams.microsoft.com",
                        "sharepoint.com",
                        "1drv.com",
                        "svc.ms",
                    ],
                ),
                &[Files, Metadata],
                false,
                true,
            ),
            // Microsoft's URL preview service fetches the linked page; this
            // app never contacts the linked site.
            flow(
                feature::LINK_PREVIEWS,
                hosts(
                    &["urlp.asm.skype.com"],
                    &["asyncgw.teams.microsoft.com", "sfbassets.com"],
                ),
                &[Messages, Metadata],
                false,
                true,
            ),
            flow(
                feature::GIFS,
                // (The media hosts, `media*.giphy.com`; not Giphy's site.)
                vec!["*.giphy.com".to_string()],
                &[Files, Metadata],
                true,
                true,
            ),
            flow(
                flow::METADATA,
                hosts(
                    &["config.teams.microsoft.com", "*.microsoft"],
                    &[
                        "microsoft.com",
                        "office.com",
                        "office.net",
                        "office365.com",
                        "officeapps.live.com",
                        "onenote.com",
                    ],
                ),
                &[Metadata],
                false,
                false,
            ),
            // After the others: the Graph host is named after the contacts
            // (see the module notes), so the calendar code asks its switch.
            flow(
                feature::CALENDAR,
                hosts(&["graph.microsoft.com"], &[]),
                &[DataCategory::Calendar],
                false,
                true,
            ),
            flow(
                feature::CALENDAR_SYNC,
                hosts(&["graph.microsoft.com"], &[]),
                &[DataCategory::Calendar],
                false,
                true,
            ),
        ],
    }
}

/// Whether `pattern` (a host or a `*.` pattern) matches `host`.
fn matches(pattern: &str, host: &str) -> bool {
    let (pattern, host) = (pattern.to_ascii_lowercase(), host.to_ascii_lowercase());
    match pattern.strip_prefix("*.") {
        Some(rest) => host.strip_suffix(rest).is_some_and(|p| p.ends_with('.')),
        None => host == pattern,
    }
}

/// How specific a match is: an exact host beats a pattern, a longer
/// pattern beats a shorter one.
fn specificity(pattern: &str) -> usize {
    if pattern.starts_with("*.") {
        pattern.len()
    } else {
        usize::MAX
    }
}

/// The flow `host` belongs to: the one with the most specific entry for it,
/// the first of them when two are equally specific. `None` for a host that
/// is not in the sheet.
#[must_use]
pub fn flow_of<'a>(sheet: &'a DataSheet, host: &str) -> Option<&'a DataFlow> {
    let mut best: Option<(usize, &DataFlow)> = None;
    for f in &sheet.flows {
        for p in f.hosts.iter().filter(|p| matches(p, host)) {
            let s = specificity(p);
            if best.is_none_or(|(b, _)| s > b) {
                best = Some((s, f));
            }
        }
    }
    best.map(|(_, f)| f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::emoticons::fun_media_host;
    use crate::auth::token_hosts::{microsoft_service_hosts, redirect_allowed};

    /// Whether the crate's host checks accept `host` over https for a
    /// request or a redirect: the token allowlists, or the GIF hosts.
    fn accepted(host: &str) -> bool {
        let url = format!("https://{host}/x");
        redirect_allowed(&url) || fun_media_host(&url)
    }

    #[test]
    fn every_host_the_allowlists_accept_is_in_the_sheet() {
        let sheet = corp_sheet();
        let (domains, exact) = microsoft_service_hosts();
        for d in domains {
            assert!(sheet.lists(d), "{d} is accepted but not in the sheet");
            let sub = format!("probe-label.{d}");
            assert!(sheet.lists(&sub), "{sub} is accepted but not in the sheet");
        }
        for h in exact {
            assert!(sheet.lists(h), "{h} is accepted but not in the sheet");
        }
        // Any host under Microsoft's own top-level domain passes the check.
        for h in ["x.microsoft", "a.b.microsoft"] {
            assert!(accepted(h) && sheet.lists(h), "{h}");
        }
        // The GIF host check, with the sample hosts Giphy uses.
        for h in ["media.giphy.com", "media0.giphy.com", "media4.giphy.com"] {
            assert!(accepted(h) && sheet.lists(h), "{h}");
        }
        assert!(accepted("teams.public.onecdn.static.microsoft"));
    }

    #[test]
    fn every_host_in_the_sheet_is_accepted_by_the_allowlists() {
        for f in corp_sheet().flows {
            for p in &f.hosts {
                let samples: Vec<String> = match p.strip_prefix("*.") {
                    // (media0 for the GIF hosts, which the check wants as `media*`.)
                    Some(rest) => vec![format!("probe-label.{rest}"), format!("media0.{rest}")],
                    None => vec![p.clone()],
                };
                assert!(
                    samples.iter().any(|s| accepted(s)),
                    "{p} (flow {}) is in the sheet but no check accepts it",
                    f.feature
                );
            }
        }
    }

    #[test]
    fn hosts_outside_the_sheet_are_not_listed() {
        let sheet = corp_sheet();
        for h in [
            "evil.example",
            "microsoft.com.evil.example",
            "evilmicrosoft.com",
            "giphy.com.evil.example",
            "tenor.com",
            "127.0.0.1",
        ] {
            assert!(!sheet.lists(h), "{h}");
        }
    }

    #[test]
    fn optional_flows_use_the_keys_of_the_switches() {
        let keys = [
            feature::ATTACHMENTS,
            feature::LINK_PREVIEWS,
            feature::GIFS,
            feature::EXTERNAL_IMAGES,
            feature::READ_RECEIPTS,
            feature::TYPING,
            feature::PRESENCE,
            feature::REACTIONS,
            feature::EDIT,
            feature::CALENDAR,
            feature::CALENDAR_SYNC,
        ];
        for f in corp_sheet().flows {
            assert_eq!(
                f.optional,
                keys.contains(&f.feature.as_str()),
                "{}",
                f.feature
            );
            assert!(
                !f.hosts.is_empty() && !f.categories.is_empty(),
                "{}",
                f.feature
            );
        }
        // Only the GIF service is a third party.
        let third: Vec<_> = corp_sheet()
            .flows
            .into_iter()
            .filter(|f| f.third_party)
            .map(|f| f.feature)
            .collect();
        assert_eq!(third, [feature::GIFS]);
    }

    /// Hosts that two flows list alike are named after the first of them;
    /// the module's notes depend on it, so a reorder must be deliberate.
    #[test]
    fn hosts_shared_by_flows_are_named_after_the_first() {
        let sheet = corp_sheet();
        let of = |h: &str| flow_of(&sheet, h).map(|f| f.feature.as_str());
        assert_eq!(of("teams.live.com"), Some(flow::MESSAGES));
        assert_eq!(
            of("us-prod.asyncgw.teams.microsoft.com"),
            Some(feature::ATTACHMENTS)
        );
        assert_eq!(of("tenant.sharepoint.com"), Some(feature::ATTACHMENTS));
        assert!(
            sheet
                .flows
                .iter()
                .all(|f| f.feature != feature::EXTERNAL_IMAGES)
        );
    }

    #[test]
    fn a_host_is_named_after_its_most_specific_flow() {
        let sheet = corp_sheet();
        let of = |h: &str| flow_of(&sheet, h).map(|f| f.feature.as_str());
        assert_eq!(of("login.microsoftonline.com"), Some(flow::ACCOUNT));
        assert_eq!(of("amer.ng.msg.teams.microsoft.com"), Some(flow::MESSAGES));
        assert_eq!(of("go.trouter.teams.microsoft.com"), Some(flow::MESSAGES));
        assert_eq!(of("teams.microsoft.com"), Some(flow::MESSAGES));
        assert_eq!(of("graph.microsoft.com"), Some(flow::CONTACTS));
        assert_eq!(of("presence.teams.microsoft.com"), Some(feature::PRESENCE));
        assert_eq!(of("us-api.asm.skype.com"), Some(feature::ATTACHMENTS));
        assert_eq!(of("urlp.asm.skype.com"), Some(feature::LINK_PREVIEWS));
        assert_eq!(of("media3.giphy.com"), Some(feature::GIFS));
        assert_eq!(of("config.teams.microsoft.com"), Some(flow::METADATA));
        assert_eq!(of("evil.example"), None);
    }
}
