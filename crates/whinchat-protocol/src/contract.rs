// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What every backend keeps, as one suite against the [`Backend`] trait (feature `contract`,
//! for tests only). Each backend's tests run it against their own mock server or fake; what a
//! call looks like on the wire stays the backend's own test.
//!
//! The suite checks: sending, editing and deleting a message; reading (also with read receipts
//! switched off); sending and fetching a file; and that a switch of the data sheet that is off
//! hides its capability and refuses its calls before any request.

use std::future::poll_fn;

use crate::privacy::feature;
use crate::{
    AccountId, AttachmentId, AttachmentSource, AttachmentUpload, Backend, CallKind, ConversationId,
    ErrorKind, MessageId, OutgoingMessage, Presence, PrivacySettings, ReactionAction, Result,
};

/// What a run needs: a signed-in backend and what its mock holds.
pub struct Fixture<'a> {
    pub backend: &'a dyn Backend,
    pub account: AccountId,
    /// A conversation with messages that may be read and written.
    pub conversation: ConversationId,
    /// An own message of `conversation` that may be edited and deleted.
    pub own_message: MessageId,
    /// An attachment of `conversation` that the mock serves, with its bytes.
    pub attachment: Option<(AttachmentId, Vec<u8>)>,
    /// How many requests the mock has seen so far; `None` where that cannot be counted.
    pub requests: Option<&'a dyn Fn() -> usize>,
}

impl Fixture<'_> {
    fn name(&self) -> &'static str {
        self.backend.id()
    }

    fn seen(&self) -> Option<usize> {
        self.requests.map(|r| r())
    }

    fn sent_since(&self, before: Option<usize>, what: &str) {
        if let (Some(b), Some(now)) = (before, self.seen()) {
            assert!(now > b, "{}: {what} sent nothing", self.name());
        }
    }

    fn nothing_since(&self, before: Option<usize>, what: &str) {
        if let (Some(b), Some(now)) = (before, self.seen()) {
            assert_eq!(now, b, "{}: {what} reached the server", self.name());
        }
    }

    fn ok<T>(&self, r: Result<T>, what: &str) -> T {
        r.unwrap_or_else(|e| panic!("{}: {what} failed: {e:?}", self.name()))
    }

    fn refused<T>(&self, r: Result<T>, what: &str) {
        match r {
            Ok(_) => panic!("{}: {what} worked with its switch off", self.name()),
            Err(e) => assert!(
                matches!(
                    e.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::Unsupported
                ),
                "{}: {what} with its switch off: {e:?}",
                self.name()
            ),
        }
    }

    async fn set_privacy(&self, p: &PrivacySettings) {
        let r = self.backend.set_privacy(&self.account, p).await;
        self.ok(r, "set_privacy");
    }

    fn upload(bytes: &[u8]) -> AttachmentUpload {
        AttachmentUpload {
            name: "contract.txt".into(),
            mime: "text/plain".into(),
            size: bytes.len() as u64,
            bytes_source: AttachmentSource::Inline(bytes.to_vec()),
            voice: None,
        }
    }

    /// The whole file, or the first error of the call or the stream.
    async fn fetch(&self, id: &AttachmentId, max_bytes: u64) -> Result<Vec<u8>> {
        let mut s = self
            .backend
            .fetch_attachment(&self.account, &self.conversation, id, max_bytes)
            .await?;
        let mut out = Vec::new();
        while let Some(chunk) = poll_fn(|cx| s.as_mut().poll_next(cx)).await {
            let chunk = chunk?;
            assert_eq!(
                chunk.offset,
                out.len() as u64,
                "{}: chunk order",
                self.name()
            );
            assert!(chunk.data.len() <= crate::CHUNK_BYTES);
            out.extend_from_slice(&chunk.data);
        }
        Ok(out)
    }
}

/// Every part of the suite, with the privacy settings of the default at the end.
pub async fn all(f: &Fixture<'_>) {
    messages(f).await;
    read_state(f).await;
    files(f).await;
    switches_off(f).await;
}

/// A message is sent; an own message is edited and deleted where the backend offers it.
pub async fn messages(f: &Fixture<'_>) {
    let (b, caps) = (f.backend, f.backend.capabilities());
    let text = |t: &str| OutgoingMessage {
        text: t.into(),
        ..OutgoingMessage::default()
    };
    let before = f.seen();
    let r = b
        .send_message_with(&f.account, &f.conversation, &text("contract message"))
        .await;
    f.ok(r, "send");
    f.sent_since(before, "send");
    if caps.edit_messages {
        let before = f.seen();
        let r = b
            .edit_message_with(
                &f.account,
                &f.conversation,
                &f.own_message,
                &text("contract edit"),
            )
            .await;
        f.ok(r, "edit");
        f.sent_since(before, "edit");
    }
    if caps.delete_messages {
        let before = f.seen();
        let r = b
            .delete_message(&f.account, &f.conversation, &f.own_message)
            .await;
        f.ok(r, "delete");
        f.sent_since(before, "delete");
    }
}

/// Reading reaches the service; with read receipts off it does not, and the switch stays.
pub async fn read_state(f: &Fixture<'_>) {
    let (b, caps) = (f.backend, f.backend.capabilities());
    f.set_privacy(&PrivacySettings::default()).await;
    let r = b.mark_read(&f.account, &f.conversation).await;
    f.ok(r, "mark_read");
    if caps.mark_unread {
        let r = b.mark_unread(&f.account, &f.conversation, true).await;
        f.ok(r, "mark_unread");
        let r = b.mark_unread(&f.account, &f.conversation, false).await;
        f.ok(r, "mark_unread(false)");
    }
    f.set_privacy(&PrivacySettings {
        read_receipts: false,
        ..PrivacySettings::default()
    })
    .await;
    let before = f.seen();
    let r = b.mark_read(&f.account, &f.conversation).await;
    f.ok(r, "mark_read with read receipts off");
    f.nothing_since(before, "mark_read with read receipts off");
    assert_eq!(
        b.capabilities().read_receipts,
        caps.read_receipts,
        "{}: the read receipts switch must stay to switch them on again",
        f.name()
    );
    f.set_privacy(&PrivacySettings::default()).await;
}

/// A small file goes up, one above the limit is refused before anything is sent, and the
/// fixture's attachment comes down whole and in order, but not past the caller's limit.
pub async fn files(f: &Fixture<'_>) {
    let (b, caps) = (f.backend, f.backend.capabilities());
    if !caps.attachments {
        return;
    }
    let before = f.seen();
    let r = b
        .send_attachment(&f.account, &f.conversation, &Fixture::upload(b"hello"))
        .await;
    f.ok(r, "send_attachment");
    f.sent_since(before, "send_attachment");
    let mut big = Fixture::upload(b"hello");
    big.size = caps.max_attachment_bytes + 1;
    let before = f.seen();
    let r = b.send_attachment(&f.account, &f.conversation, &big).await;
    assert_eq!(
        r.map_err(|e| e.kind()),
        Err(ErrorKind::InvalidInput),
        "{}: a file above max_attachment_bytes",
        f.name()
    );
    f.nothing_since(before, "a file above max_attachment_bytes");
    if let Some((id, bytes)) = &f.attachment {
        let before = f.seen();
        let got = f.ok(f.fetch(id, u64::MAX).await, "fetch_attachment");
        assert_eq!(&got, bytes, "{}: the fetched file", f.name());
        f.sent_since(before, "fetch_attachment");
        let r = f.fetch(id, bytes.len() as u64 - 1).await;
        assert_eq!(
            r.map_err(|e| e.kind()),
            Err(ErrorKind::InvalidInput),
            "{}: a file above the caller's limit",
            f.name()
        );
    }
}

/// Each optional flow of the data sheet, switched off on its own: its capability is off and
/// its calls are refused before any request. Typing is sent by no call of the trait, so no
/// backend shows a switch for it.
pub async fn switches_off(f: &Fixture<'_>) {
    let b = f.backend;
    let (a, c, m) = (&f.account, &f.conversation, &f.own_message);
    for flow in b.data_sheet().flows.iter().filter(|x| x.optional) {
        let key = flow.feature.as_str();
        f.set_privacy(&PrivacySettings {
            disabled_features: [key.to_string()].into(),
            ..PrivacySettings::default()
        })
        .await;
        let caps = b.capabilities();
        let off = |on: bool, what: &str| {
            assert!(!on, "{}: {key} is off, but {what} is offered", f.name());
        };
        let before = f.seen();
        match key {
            feature::ATTACHMENTS => {
                off(caps.attachments, "attachments");
                off(caps.voice_messages, "voice_messages");
                f.refused(
                    b.send_attachment(a, c, &Fixture::upload(b"hello")).await,
                    "send_attachment",
                );
                if let Some((id, _)) = &f.attachment {
                    f.refused(f.fetch(id, u64::MAX).await, "fetch_attachment");
                }
            }
            feature::REACTIONS => {
                off(caps.reactions, "reactions");
                f.refused(
                    b.react(a, c, m, "\u{1f44d}", ReactionAction::Add).await,
                    "react",
                );
            }
            feature::EDIT => {
                off(caps.edit_messages, "edit_messages");
                off(caps.delete_messages, "delete_messages");
                let edit = OutgoingMessage {
                    text: "x".into(),
                    ..OutgoingMessage::default()
                };
                f.refused(b.edit_message_with(a, c, m, &edit).await, "edit");
                f.refused(b.delete_message(a, c, m).await, "delete");
            }
            feature::PRESENCE => {
                off(caps.presence, "presence");
                f.refused(
                    b.set_presence(a, Some(Presence::Available)).await,
                    "set_presence",
                );
                if let Ok(p) = b.presence(a).await {
                    assert_eq!(p, Presence::Unknown, "{}: presence while off", f.name());
                }
            }
            feature::CALLS => {
                off(
                    caps.call_audio || caps.call_video || caps.call_screen_share,
                    "calls",
                );
                f.refused(b.start_call(a, c, CallKind::Audio).await, "start_call");
            }
            feature::CALENDAR => {
                off(
                    caps.calendar || caps.calendar_read || caps.calendar_write,
                    "the calendar",
                );
                f.refused(b.list_calendars(a).await, "list_calendars");
            }
            feature::LINK_PREVIEWS => off(caps.link_previews, "link_previews"),
            "people-search" => {
                off(caps.people_search, "people_search");
                f.refused(b.search_people(a, "contract", 5).await, "search_people");
            }
            "sso-sign-in" => {
                off(caps.sso_sign_in, "sso_sign_in");
                f.refused(b.sso_options().await, "sso_options");
            }
            // The privacy page's own switches (see `read_state`), and flows without a call of
            // the trait.
            _ => {}
        }
        f.nothing_since(before, key);
    }
    f.set_privacy(&PrivacySettings::default()).await;
    assert!(
        !b.capabilities().typing_indicator,
        "{}: no call of the trait sends typing, so its switch must not show",
        f.name()
    );
}
