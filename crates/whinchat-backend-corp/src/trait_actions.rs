// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The message actions of the [`whinchat_protocol::Backend`] trait for the
//! corporate service: replies and mentions on send, edit, delete, reactions,
//! people search for mention completion, and the matching state on
//! [`Message`] and in [`Event`]s.
//!
//! The requests themselves are the ones the crate already has
//! ([`crate::api::messages`], [`crate::api::contacts`]); this module wires the
//! trait to them. Rules that hold for every action here:
//!
//! - The account is checked first, then the person's privacy switches (an
//!   action whose feature is switched off fails with `PermissionDenied`
//!   before any request), then the arguments, then the network. The hosts an
//!   action contacts are the chat service's, which the data sheet lists (the
//!   guard refuses any connection to a host it does not list).
//! - Outgoing text is escaped character by character ([`crate::teams_mentions`]);
//!   nothing the person typed can become markup.
//! - Errors are classified by HTTP status (also those of `error_for_status`),
//!   and say nothing of the message.

use crate::net::Capped as _;
use serde_json::Value;
use whinchat_protocol::privacy::feature;
use whinchat_protocol::{
    AccountId, BoxFuture, ConversationId, Error, ErrorKind, Event, Mention, Message, MessageId,
    MuteSetting, OutgoingMessage, Person, Reaction, ReactionAction, ReplyRef, Result,
};

use crate::api::client::{HttpError, TeamsClient};
use crate::api::messages::{self, MessageView, Quote};
use crate::api::msgactions;
use crate::api::{contacts, path_segment};
use crate::corp_backend::{
    CorpBackend, client, is_me, iso_to_ms, map_error, not_signed_in, sender_of,
};
use crate::security::Guard;
use crate::teams_mentions::{self as mentions, Composed};

/// The most people `search_people` returns whatever `limit` says.
const MAX_PEOPLE: usize = 25;
/// How long a quote's preview is (Teams cuts its own at about this).
const PREVIEW_CHARS: usize = 200;

// --- The reactions Teams knows by name ---

/// Service key, client key and emoji of the reactions the trait offers (the
/// six Teams' reaction bar has).
const REACTIONS: [(&str, &str, &str); 6] = [
    ("like", "yes", "\u{1F44D}"),
    ("heart", "heart", "\u{2764}"),
    ("laugh", "laugh", "\u{1F606}"),
    ("surprised", "surprised", "\u{1F62E}"),
    ("sad", "sad", "\u{1F622}"),
    ("angry", "angry", "\u{1F620}"),
];

/// Without the variation selector, so `❤` and `❤️` are one emoji.
fn bare(emoji: &str) -> String {
    emoji.chars().filter(|c| *c != '\u{FE0F}').collect()
}

/// The key the service wants for `emoji`, if it is one of the six.
pub(crate) fn key_of_emoji(emoji: &str) -> Option<&'static str> {
    let wanted = bare(emoji.trim());
    REACTIONS
        .iter()
        .find(|(_, _, e)| *e == wanted)
        .map(|(key, _, _)| *key)
}

/// The emoji a reaction key shows as: the six by name, an id that is a code
/// point list (`1f600_grinning`) as that character, else a neutral face.
pub(crate) fn emoji_of_key(key: &str) -> String {
    if let Some((_, _, e)) = REACTIONS.iter().find(|(s, c, _)| *s == key || *c == key) {
        return (*e).to_string();
    }
    let codes = key.split('_').next().unwrap_or_default();
    let decoded: Option<String> = codes
        .split('-')
        .map(|h| {
            (!h.is_empty() && h.len() <= 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| u32::from_str_radix(h, 16).ok().and_then(char::from_u32))
                .flatten()
                .filter(|c| !crate::text::hides_or_reorders(*c))
        })
        .collect();
    match decoded {
        Some(s) if !s.is_empty() && s.chars().count() <= 8 && key.contains('_') => s,
        _ => "\u{1F642}".to_string(),
    }
}

// --- What a message carries besides its text ---

/// The parts of a [`Message`] the message actions add, worked out from the
/// service's message and its [`MessageView`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActionState {
    pub reactions: Vec<Reaction>,
    pub edited: bool,
    pub reply_to: Option<ReplyRef>,
    pub mentions: Vec<Mention>,
    /// The service marks the message as mentioning the account (its mention
    /// data names the own id or a tag the account is in), never a guess from
    /// the text.
    pub mentions_me: bool,
}

/// Whether a property says "yes, this happened": there, not null, not
/// empty, not zero. (The service writes times as numbers or as text.)
pub(crate) fn marked(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.trim().is_empty() && s.trim() != "0",
        Some(Value::Number(n)) => n.as_i64() != Some(0),
        Some(Value::Bool(b)) => *b,
        Some(_) => true,
    }
}

pub(crate) fn reply_of(q: &Quote) -> ReplyRef {
    let some = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_string());
    ReplyRef {
        id: MessageId(q.message_id.clone()),
        sender_name: some(&q.sender_name),
        preview: some(&q.preview),
    }
}

/// The reactions of a view, one entry per emoji (reactions the trait cannot
/// tell apart by emoji, keys it has no emoji for, are added up).
fn reactions_of(view: &MessageView) -> Vec<Reaction> {
    let mut out: Vec<Reaction> = Vec::new();
    for r in &view.reactions {
        let emoji = emoji_of_key(&r.key);
        let count = u32::try_from(r.count).unwrap_or(u32::MAX);
        match out.iter_mut().find(|o| o.emoji == emoji) {
            Some(o) => {
                o.count = o.count.saturating_add(count);
                o.mine |= r.mine;
            }
            None => out.push(Reaction {
                emoji,
                count,
                mine: r.mine,
            }),
        }
    }
    out
}

/// The action state of the message `raw` (as the service sent it) that
/// `view` was made of.
pub(crate) fn state_of(raw: &Value, view: &MessageView) -> ActionState {
    let found = if view.deleted {
        Vec::new()
    } else {
        mentions::marks(
            raw.get("content")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            raw.pointer("/properties/mentions").unwrap_or(&Value::Null),
        )
    };
    ActionState {
        reactions: reactions_of(view),
        edited: view.edited,
        reply_to: view.quote.as_ref().map(reply_of),
        mentions: mentions::locate(
            &crate::rich_out::display_text(&view.html, &view.text),
            &found,
        ),
        mentions_me: view.mentions_me && !view.deleted,
    }
}

/// The trait's message for a view of a pushed (or fetched) message.
fn message_of(
    conversation: &ConversationId,
    view: &MessageView,
    raw: &Value,
    me: Option<&str>,
) -> Message {
    let state = state_of(raw, view);
    Message {
        id: MessageId(view.id.clone()),
        conversation: conversation.clone(),
        from_me: is_me(&view.sender_mri, me),
        sender: sender_of(&view.sender, &view.sender_mri),
        text: crate::rich_out::display_text(&view.html, &view.text),
        sent_at_ms: iso_to_ms(&view.time),
        attachments: view
            .files
            .iter()
            .map(|f| whinchat_protocol::sanitize_filename(&f.name))
            .collect(),
        attachment_info: crate::attachments::infos(&view.files),
        reactions: state.reactions,
        edited: state.edited,
        deleted: view.deleted,
        reply_to: state.reply_to,
        mentions: state.mentions,
        mentions_me: state.mentions_me,
        ..Message::default()
    }
}

// --- Events from pushes ---

/// The edits, deletions and reaction changes in one chat-service push, as
/// events. A push that only brings a new message gives none (the live
/// message events come from [`crate::event_hub::message_events`]).
pub(crate) fn change_events(json: &str, me: Option<&str>) -> Vec<Event> {
    let mut out = Vec::new();
    for ev in crate::event_hub::chat_events(json) {
        let kind = ev.get("resourceType").and_then(Value::as_str);
        if !matches!(kind, Some("NewMessage" | "MessageUpdate")) {
            continue;
        }
        let Some(r) = ev.get("resource") else {
            continue;
        };
        let message_type = r
            .get("messagetype")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !(message_type == "Text" || message_type.starts_with("RichText")) {
            continue;
        }
        let Some(conversation) = crate::event_hub::event_conversation_id(&ev) else {
            continue;
        };
        // (A channel reply's link names its post too; the conversation is the
        // channel.)
        let conversation = ConversationId(
            conversation
                .split(';')
                .next()
                .unwrap_or_default()
                .to_string(),
        );
        let id = r.get("id").and_then(Value::as_str).unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        let props = r.get("properties");
        let deleted =
            marked(r.get("deletetime")) || marked(props.and_then(|p| p.get("deletetime")));
        let edited = !deleted
            && (r.get("skypeeditedid").is_some() || marked(props.and_then(|p| p.get("edittime"))));
        if deleted {
            out.push(Event::MessageDeleted {
                conversation,
                message: MessageId(id.to_string()),
            });
            continue;
        }
        let reacted =
            kind == Some("MessageUpdate") && props.is_some_and(|p| p.get("emotions").is_some());
        if !edited && !reacted {
            continue;
        }
        let Some(view) = messages::message_view(r, me.unwrap_or_default(), "") else {
            continue;
        };
        if edited {
            let mut m = message_of(&conversation, &view, r, me);
            m.edited = true;
            out.push(Event::MessageEdited(m));
        } else {
            out.push(Event::ReactionsChanged {
                conversation,
                message: MessageId(view.id.clone()),
                reactions: reactions_of(&view),
            });
        }
    }
    out
}

// --- Errors ---

/// What an HTTP status means for the person.
fn kind_of_status(status: u16) -> ErrorKind {
    match status {
        401 => ErrorKind::SessionExpired,
        403 => ErrorKind::PermissionDenied,
        404 | 410 => ErrorKind::NotFound,
        409 | 412 => ErrorKind::Conflict,
        429 => ErrorKind::RateLimited,
        400 | 413 | 422 => ErrorKind::InvalidInput,
        500..=599 => ErrorKind::Network,
        _ => ErrorKind::Service,
    }
}

/// [`map_error`], and the status of a reply that `error_for_status` turned
/// into a `reqwest` error (a request that does not go through the chat
/// service's own checks) read the same way, with edit conflicts told apart.
fn action_error(e: &anyhow::Error) -> Error {
    let from_http = e
        .chain()
        .find_map(|c| c.downcast_ref::<HttpError>())
        .map(|h| h.status);
    let from_reqwest = e
        .chain()
        .find_map(|c| c.downcast_ref::<reqwest::Error>())
        .and_then(reqwest::Error::status)
        .map(|s| s.as_u16());
    let refused = e
        .chain()
        .any(|c| c.downcast_ref::<crate::security::Refusal>().is_some());
    // (An answer that is not what was asked for is the service's fault, not
    // the network's: trying again does not help.)
    let unreadable = e
        .chain()
        .filter_map(|c| c.downcast_ref::<reqwest::Error>())
        .any(|r| r.is_decode() || r.is_body());
    match from_http.or(from_reqwest) {
        Some(status) if !refused => Error::new(
            kind_of_status(status),
            format!("The service answered with HTTP status {status}"),
        ),
        _ if unreadable && !refused => Error::new(
            ErrorKind::Service,
            "The service's answer was not understood",
        ),
        _ => map_error(e),
    }
}

fn invalid(text: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, text)
}

/// Fails with `PermissionDenied` when the person switched `key` off.
fn allowed(key: &str, what: &str) -> Result<()> {
    if Guard::current().feature_allowed(key) {
        Ok(())
    } else {
        Err(Error::new(
            ErrorKind::PermissionDenied,
            format!("{what} is switched off"),
        ))
    }
}

/// The body of a message of `msg`, which must not be empty.
fn compose(msg: &OutgoingMessage) -> Result<Composed> {
    if msg.text.trim().is_empty() {
        return Err(invalid("The message is empty"));
    }
    crate::rich_out::compose_message(msg).map_err(|e| invalid(e.describe()))
}

// --- Requests ---

fn conversation_url(client: &TeamsClient, conversation: &str) -> String {
    format!(
        "{}/v1/users/ME/conversations/{}/messages",
        client.chat_service_url(),
        path_segment(conversation)
    )
}

/// The quote card for a reply to `id`: read from the service, so a reply to a
/// message that is not there (any more) fails, and nobody can quote a text
/// of their own making.
async fn quote_of(client: &TeamsClient, conversation: &str, id: &MessageId) -> Result<Quote> {
    if id.0.is_empty() {
        return Err(invalid("No message to reply to"));
    }
    let view = messages::read_message(client, conversation, &id.0)
        .await
        .map_err(|e| action_error(&e))?;
    if view.deleted {
        return Err(Error::new(
            ErrorKind::NotFound,
            "The message to reply to was deleted",
        ));
    }
    let preview = if view.quote_text.trim().is_empty() {
        view.text.chars().take(PREVIEW_CHARS).collect()
    } else {
        view.quote_text.chars().take(PREVIEW_CHARS).collect()
    };
    Ok(Quote {
        message_id: view.id,
        sender_mri: view.sender_mri,
        sender_name: view.sender,
        preview,
    })
}

/// The body of a message with mentions and/or a quote.
fn send_body(client: &TeamsClient, composed: &Composed, quote: Option<&Quote>) -> Value {
    let content = match quote {
        Some(q) => format!("{}{}", messages::quote_html(q), composed.html),
        None => composed.html.clone(),
    };
    let mut body = serde_json::json!({
        "content": content,
        "messagetype": "RichText/Html",
        "contenttype": "text",
        "clientmessageid": crate::api::outbox::new_client_message_id(),
        "properties": {
            "mentions": composed.property,
            "formatVariant": "TEAMS",
        },
    });
    if let Some(name) = client.display_name() {
        body["imdisplayname"] = Value::String(name);
    }
    if let Some(q) = quote {
        body["properties"]["qtdMsgs"] = messages::quoted_messages_property(q).into();
    }
    body
}

/// The service's edit PUT body for the message `original`, with `composed`.
fn edit_put_body(original: &Value, composed: &Composed) -> Value {
    let (quote, _) = messages::split_quote(
        original
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    let mut body = messages::edit_body(
        original,
        &composed.html,
        quote.as_ref(),
        crate::clock::now_ms(),
    );
    body["properties"]["mentions"] = composed.property.clone().into();
    body
}

impl CorpBackend {
    /// `Backend::send_message_with`.
    pub(crate) fn act_send_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        use whinchat_protocol::Backend;
        if message.is_plain() && message.format.is_none() {
            return self.send_message(account, conversation, &message.text);
        }
        self.scoped(async move {
            Self::holds(account)?;
            let composed = compose(message)?;
            let client = client().await?;
            let quote = match &message.reply_to {
                Some(id) => Some(quote_of(&client, &conversation.0, id).await?),
                None => None,
            };
            let body = send_body(&client, &composed, quote.as_ref());
            client
                .chat_post(&conversation_url(&client, &conversation.0), &body)
                .await
                .map_err(|e| action_error(&e))?;
            Ok(())
        })
    }

    /// `Backend::edit_message`.
    pub(crate) fn act_edit<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        text: &'a str,
        list: &'a [Mention],
    ) -> BoxFuture<'a, Result<()>> {
        let edit = OutgoingMessage {
            text: text.to_string(),
            mentions: list.to_vec(),
            ..OutgoingMessage::default()
        };
        Box::pin(async move {
            self.act_edit_with(account, conversation, message, &edit)
                .await
        })
    }

    /// `Backend::edit_message_with`.
    pub(crate) fn act_edit_with<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        edit: &'a OutgoingMessage,
    ) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            Self::holds(account)?;
            allowed(feature::EDIT, "Editing messages")?;
            if message.0.is_empty() {
                return Err(invalid("No message to edit"));
            }
            let composed = compose(edit)?;
            let client = client().await?;
            let url = format!(
                "{}/{}",
                conversation_url(&client, &conversation.0),
                path_segment(&message.0)
            );
            let original: Value = client
                .chat_get(&url)
                .await
                .map_err(|e| action_error(&e))?
                .json_capped()
                .await
                .map_err(|_| {
                    Error::new(ErrorKind::Service, "The service's answer is not a message")
                })?;
            // Only an own, living, editable message: the service would refuse
            // the rest too, but not before the request went out.
            let from = original
                .get("from")
                .and_then(Value::as_str)
                .and_then(|f| f.rsplit("/contacts/").next())
                .unwrap_or_default();
            let me = client.self_mri().ok_or_else(not_signed_in)?;
            if !from.is_empty() && !from.eq_ignore_ascii_case(&me) {
                return Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "Only your own messages can be edited",
                ));
            }
            if marked(original.pointer("/properties/deletetime"))
                || marked(original.get("deletetime"))
            {
                return Err(Error::new(ErrorKind::NotFound, "The message was deleted"));
            }
            if messages::edit_excluded(&original) {
                return Err(invalid("This message cannot be edited"));
            }
            let body = edit_put_body(&original, &composed);
            client
                .chat_request(reqwest::Method::PUT, &url, &body)
                .await
                .map_err(|e| action_error(&e))?;
            Ok(())
        })
    }

    /// `Backend::delete_message`.
    pub(crate) fn act_delete<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
    ) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            Self::holds(account)?;
            allowed(feature::EDIT, "Deleting messages")?;
            if message.0.is_empty() {
                return Err(invalid("No message to delete"));
            }
            let client = client().await?;
            messages::delete_message(&client, &conversation.0, &message.0)
                .await
                .map_err(|e| action_error(&e))
        })
    }

    /// `Backend::react`.
    pub(crate) fn act_react<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        message: &'a MessageId,
        emoji: &'a str,
        action: ReactionAction,
    ) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            Self::holds(account)?;
            allowed(feature::REACTIONS, "Reactions are")?;
            let on = match action {
                ReactionAction::Add => true,
                ReactionAction::Remove => false,
                _ => return Err(invalid("This reaction action is not supported")),
            };
            if message.0.is_empty() {
                return Err(invalid("No message to react to"));
            }
            let key =
                key_of_emoji(emoji).ok_or_else(|| invalid("This reaction is not available"))?;
            let client = client().await?;
            messages::set_reaction(&client, &conversation.0, &message.0, key, on)
                .await
                .map_err(|e| action_error(&e))
        })
    }

    /// `Backend::set_muted`: the conversation property `alerts`. Teams has no time for it:
    /// `Until` mutes for good and the caller takes the mute back at the time.
    pub(crate) fn act_set_muted<'a>(
        &'a self,
        account: &'a AccountId,
        conversation: &'a ConversationId,
        mute: MuteSetting,
    ) -> BoxFuture<'a, Result<()>> {
        self.scoped(async move {
            Self::holds(account)?;
            if conversation.0.is_empty() {
                return Err(invalid("No conversation to mute"));
            }
            let client = client().await?;
            msgactions::set_chat_muted(&client, &conversation.0, mute != MuteSetting::Off)
                .await
                .map_err(|e| action_error(&e))
        })
    }

    /// `Backend::search_people`.
    pub(crate) fn act_search_people<'a>(
        &'a self,
        account: &'a AccountId,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Person>>> {
        self.scoped(async move {
            Self::holds(account)?;
            let query = query.trim();
            if query.is_empty() || limit == 0 {
                return Ok(Vec::new());
            }
            let client = client().await?;
            let me = client.self_mri();
            let found = contacts::search_people(&client, query)
                .await
                .map_err(|e| action_error(&e))?;
            Ok(found
                .into_iter()
                .filter(|c| mentions::valid_id(&c.mri) && !is_me(&c.mri, me.as_deref()))
                .map(|c| Person {
                    id: AccountId(c.mri),
                    display_name: c.name,
                    detail: [c.mail, c.upn].into_iter().find(|d| !d.is_empty()),
                })
                .take(limit.min(MAX_PEOPLE))
                .collect())
        })
    }
}
