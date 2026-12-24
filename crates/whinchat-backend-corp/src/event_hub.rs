// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! In-process hub for Trouter push events, so embedders (the desktop app)
//! receive them as data instead of only seeing them printed.
//!
//! Based on the event hub and data-frame decoding by @mrowlinson in
//! eisbaw/ost#10 and eisbaw/ost#89. This version uses a broadcast channel,
//! so each subscriber is woken per event instead of polling a queue.

use crate::instance::Scoped;

use serde_json::Value;
use tokio::sync::broadcast;

/// What a pushed event is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    /// A chat-service event: new or edited message, conversation update.
    Chat,
    /// A call notification (incoming call, call state).
    Call,
    /// Trouter (re)connected; `json` is empty. Teams replays its offline
    /// queue then.
    Connected,
    /// The Trouter connection broke and is being re-established; `json` is
    /// empty.
    Disconnected,
    /// A Better Together command from one of the user's Teams devices
    /// (`api::better_together::Message` JSON), already acknowledged.
    BetterTogether,
    /// A message on a room remote session (`{url, body}`: the Trouter path
    /// it came to and its JSON body), already acknowledged.
    RoomRemote,
    /// Your calendar changed (an event created, updated or deleted, by you
    /// anywhere or by someone else): Teams' `tpsUpdate/calendar` push, a
    /// `CalendarScenario` (`{eventType, rawPayload: {ActionType,
    /// EventInfo}}`). Teams' calendar reloads on it.
    Calendar,
    /// A presence push (`{"presence": [{mri, presence: {…}}]}`) for the
    /// people the socket follows (`api::presence::parse_push`).
    Presence,
}

/// One pushed event; `json` is the decoded event body.
#[derive(Debug, Clone)]
pub struct Event {
    pub kind: EventKind,
    pub json: String,
}

/// Events buffered per slow subscriber before the oldest are dropped.
const CAPACITY: usize = 1024;

/// The current instance's hub: another instance's events never reach it.
fn sender() -> &'static broadcast::Sender<Event> {
    static TX: Scoped<broadcast::Sender<Event>> = Scoped::new(|| broadcast::channel(CAPACITY).0);
    &TX
}

/// Publish one event. Never blocks; with no subscribers it is dropped.
pub fn publish(kind: EventKind, json: String) {
    let _ = sender().send(Event { kind, json });
}

/// Receive every event published from now on.
pub fn subscribe() -> broadcast::Receiver<Event> {
    sender().subscribe()
}

/// The conversation ids a chat-service event changed. Handles a single
/// event or an `eventMessages` batch, and reads the id from
/// `resource.conversationLink` (`…/conversations/<id>`), `resourceLink`, or
/// `resource.id` for conversation updates.
fn conversation_ids_in(events: &[Value]) -> Vec<String> {
    let mut ids = Vec::new();
    for ev in events {
        if is_control(ev) {
            continue;
        }
        if let Some(id) = event_conversation_id(ev)
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids
}

/// The conversations a chat-service event brought a new message to from
/// someone other than `me` (an MRI): the ones it makes unread, as Teams
/// does. Conversation and thread updates (a chat hidden or shown by any of
/// your clients, members, read horizons) and your own messages (sent from
/// another device) leave the unread state alone. Ids as `conversation_ids`.
fn unread_conversation_ids_in(events: &[Value], me: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for ev in events {
        let new_message = ev
            .get("resourceType")
            .and_then(|t| t.as_str())
            .is_some_and(|t| t == "NewMessage");
        if !new_message || is_control(ev) || is_read_horizon(ev) {
            continue;
        }
        let from = ev
            .pointer("/resource/from")
            .and_then(|f| f.as_str())
            .and_then(|f| f.rsplit("/contacts/").next())
            .unwrap_or_default();
        if !me.is_empty() && from.eq_ignore_ascii_case(me) {
            continue;
        }
        if let Some(id) = event_conversation_id(ev)
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids
}

/// The events of a chat-service push: a single event or an
/// `eventMessages` batch (none when it isn't JSON).
pub(crate) fn chat_events(json: &str) -> Vec<Value> {
    let Ok(mut v) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    match v.get_mut("eventMessages").map(Value::take) {
        Some(Value::Array(list)) => list,
        Some(other) => {
            // (not a batch after all: the event as it came)
            v["eventMessages"] = other;
            vec![v]
        }
        None => vec![v],
    }
}

/// A chat-service push, parsed once for everything read from it (each
/// free function below parses its argument anew).
pub struct ChatPush {
    events: Vec<Value>,
}

impl ChatPush {
    pub fn parse(json: &str) -> Self {
        Self {
            events: chat_events(json),
        }
    }

    /// [`conversation_ids`].
    pub fn conversation_ids(&self) -> Vec<String> {
        conversation_ids_in(&self.events)
    }

    /// [`unread_conversation_ids`].
    pub fn unread_conversation_ids(&self, me: &str) -> Vec<String> {
        unread_conversation_ids_in(&self.events, me)
    }

    /// [`notification_streams`].
    pub fn notification_streams(&self) -> Vec<String> {
        notification_streams_in(&self.events)
    }

    /// [`call_activity`].
    pub fn call_activity(&self) -> bool {
        call_activity_in(&self.events)
    }

    /// [`message_events`].
    pub fn message_events(&self) -> Vec<PushedMessage> {
        message_events_in(&self.events)
    }

    /// [`typing_events`].
    pub fn typing_events(&self) -> Vec<Typing> {
        typing_events_in(&self.events)
    }

    /// The new messages this push carries whole, by conversation: what a
    /// client can show straight from the push, as Teams does, instead of
    /// fetching the conversation's page again. A conversation is
    /// `complete` when that is everything the push says about it; any
    /// other event for it (an edit, a delete, a reaction, a read receipt,
    /// a member change, a message without its content) still needs the
    /// fetch. Typing indicators say nothing either way. Only chats (not a
    /// channel, its posts or replies, nor a `48:` stream) are listed.
    pub fn whole_messages(&self) -> Vec<WholeMessages> {
        whole_messages_in(&self.events)
    }
}

/// The new messages a push carries whole for one chat
/// ([`ChatPush::whole_messages`]).
#[derive(Debug, Clone, PartialEq)]
pub struct WholeMessages {
    pub conversation_id: String,
    /// The messages, as the chat service lists them in a conversation's
    /// page (the push's `resource`), in the push's order.
    pub messages: Vec<Value>,
    /// Nothing else in the push is about this chat.
    pub complete: bool,
}

/// Message types shown from a push without a fetch: a person's (or bot's)
/// text and rich text. Cards, media, calls and system events have parts a
/// page adds (names, recaps, linked calls), so they're fetched.
const WHOLE_MESSAGE_TYPES: [&str; 3] = ["Text", "RichText", "RichText/Html"];

/// Whether an event is a new message a client can show as it came: a
/// `NewMessage` of a [`WHOLE_MESSAGE_TYPES`] type in a chat, not an edit or
/// a delete, with its id, sender, time and content.
fn is_whole_new_message(ev: &Value) -> bool {
    if ev.get("resourceType").and_then(Value::as_str) != Some("NewMessage") {
        return false;
    }
    let Some(r) = ev.get("resource") else {
        return false;
    };
    let text = |k: &str| r.get(k).and_then(Value::as_str);
    let has = |k: &str| text(k).is_some_and(|v| !v.is_empty());
    let kind = text("messagetype").unwrap_or_default();
    // (An edit of an older message, Skype's way, or a delete.)
    let changed = r.get("skypeeditedid").is_some()
        || r.get("deletetime").is_some()
        || r.pointer("/properties/deletetime").is_some()
        || r.pointer("/properties/edittime").is_some();
    // The chat service numbers messages by arrival; a page orders by it.
    let numbered =
        text("id").is_some_and(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()));
    WHOLE_MESSAGE_TYPES.contains(&kind)
        && !changed
        && numbered
        && has("from")
        && (has("originalarrivaltime") || has("composetime"))
        && text("content").is_some()
        // A channel reply's link names its post (`…;messageid=<post>`).
        && text("conversationLink").is_some_and(|l| !l.contains(";messageid="))
}

/// Whether a conversation id is a chat's (not a channel's or a stream's).
fn is_chat_conversation(id: &str) -> bool {
    (id.starts_with("19:") || id.starts_with("8:"))
        && !id.contains(';')
        && !id.ends_with("@thread.tacv2")
        && !id.ends_with("@thread.skype")
}

/// [`ChatPush::whole_messages`].
fn whole_messages_in(events: &[Value]) -> Vec<WholeMessages> {
    let mut out: Vec<WholeMessages> = Vec::new();
    for ev in events {
        if is_control(ev) {
            continue;
        }
        let Some(id) = event_conversation_id(ev) else {
            continue;
        };
        let whole = is_chat_conversation(&id) && is_whole_new_message(ev);
        let i = if let Some(i) = out.iter().position(|w| w.conversation_id == id) {
            i
        } else {
            out.push(WholeMessages {
                conversation_id: id,
                messages: Vec::new(),
                complete: true,
            });
            out.len() - 1
        };
        if whole && let Some(r) = ev.get("resource") {
            out[i].messages.push(r.clone());
        } else {
            out[i].complete = false;
        }
    }
    out
}

/// The conversation ids a chat-service event changed. Handles a single
/// event or an `eventMessages` batch, and reads the id from
/// `resource.conversationLink` (`…/conversations/<id>`), `resourceLink`, or
/// `resource.id` for conversation updates.
pub fn conversation_ids(json: &str) -> Vec<String> {
    ChatPush::parse(json).conversation_ids()
}

/// The conversations a chat-service event brought a new message to from
/// someone other than `me` (an MRI): the ones it makes unread, as Teams
/// does. Conversation and thread updates (a chat hidden or shown by any of
/// your clients, members, read horizons) and your own messages (sent from
/// another device) leave the unread state alone. Ids as `conversation_ids`.
pub fn unread_conversation_ids(json: &str, me: &str) -> Vec<String> {
    ChatPush::parse(json).unread_conversation_ids(me)
}

/// The conversations a push names as Activity threads (Teams free's feed,
/// threadType `streamofnotifications`, made when the first activity
/// comes).
pub fn notification_streams(json: &str) -> Vec<String> {
    ChatPush::parse(json).notification_streams()
}

/// Whether a chat-service push says a call started or ended in a chat
/// (a `NewMessage` of type `Event/Call`: a meeting or call starting, or its
/// `<ended/>` record). Your call on another device starts and ends with
/// one, so the user call store is worth reading again then (Teams hears
/// of it as `SlimCore`'s pushed `ActiveCallStart` / `ActiveCallEnd`).
pub fn call_activity(json: &str) -> bool {
    ChatPush::parse(json).call_activity()
}

/// New user messages (text and rich text) in a chat-service event; typing
/// and other control messages, edits and system events are skipped.
pub fn message_events(json: &str) -> Vec<PushedMessage> {
    ChatPush::parse(json).message_events()
}

/// Typing indicators in a chat-service event (`Control/Typing` and
/// `Control/ClearTyping` messages).
pub fn typing_events(json: &str) -> Vec<Typing> {
    ChatPush::parse(json).typing_events()
}

/// Someone read the chat (`ThreadActivity/MemberConsumptionHorizonUpdate`,
/// how Teams free pushes a read receipt): it changes the Seen marks, not
/// what is unread.
pub(crate) fn is_read_horizon(ev: &serde_json::Value) -> bool {
    ev.pointer("/resource/messagetype")
        .and_then(|t| t.as_str())
        .is_some_and(|t| t.eq_ignore_ascii_case("ThreadActivity/MemberConsumptionHorizonUpdate"))
}

/// The conversations a push names as Activity threads (Teams free's feed,
/// threadType `streamofnotifications`, made when the first activity
/// comes).
fn notification_streams_in(events: &[Value]) -> Vec<String> {
    let mut ids = Vec::new();
    for ev in events {
        let Some(r) = ev.get("resource") else {
            continue;
        };
        let kind = [
            "/threadtype",
            "/threadProperties/threadType",
            "/properties/threadType",
        ]
        .iter()
        .find_map(|p| r.pointer(p).and_then(|t| t.as_str()));
        if !kind.is_some_and(|k| k.eq_ignore_ascii_case("streamofnotifications")) {
            continue;
        }
        let id = event_conversation_id(ev)
            .or_else(|| r.get("id").and_then(|i| i.as_str()).map(str::to_string));
        if let Some(id) = id.filter(|i| i.starts_with("19:"))
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids
}

/// Typing indicators and other control messages change nothing shown.
fn is_control(ev: &serde_json::Value) -> bool {
    ev.pointer("/resource/messagetype")
        .and_then(|t| t.as_str())
        .is_some_and(|t| t.starts_with("Control/"))
}

/// The conversation an event is about (chats "19:…", "48:…" streams and
/// one-on-ones "8:…" only).
pub(crate) fn event_conversation_id(ev: &serde_json::Value) -> Option<String> {
    let resource = ev.get("resource");
    // Messages link to …/conversations/<id>; thread changes (members,
    // read horizons) to …/threads/<id>. A channel reply's link names its
    // post too ("…@thread.tacv2;messageid=<post>"): the conversation is the
    // channel.
    let from_link = |link: Option<&serde_json::Value>| {
        let l = link.and_then(|l| l.as_str())?;
        l.split("/conversations/")
            .nth(1)
            .or_else(|| l.split("/threads/").nth(1))
            .map(|rest| {
                rest.split(['/', '?', ';'])
                    .next()
                    .unwrap_or(rest)
                    .to_string()
            })
    };
    from_link(resource.and_then(|r| r.get("conversationLink")))
        .or_else(|| from_link(ev.get("resourceLink")))
        .or_else(|| {
            let is_conv = ev
                .get("resourceType")
                .and_then(|t| t.as_str())
                .is_some_and(|t| t.eq_ignore_ascii_case("ConversationUpdate"));
            is_conv
                .then(|| resource.and_then(|r| r.get("id")).and_then(|i| i.as_str()))
                .flatten()
                .map(str::to_string)
        })
        .filter(|i| i.starts_with("19:") || i.starts_with("48:") || i.starts_with("8:"))
}

/// Whether a chat-service push says a call started or ended in a chat
/// (a `NewMessage` of type `Event/Call`: a meeting or call starting, or its
/// `<ended/>` record). Your call on another device starts and ends with
/// one, so the user call store is worth reading again then (Teams hears
/// of it as `SlimCore`'s pushed `ActiveCallStart` / `ActiveCallEnd`).
fn call_activity_in(events: &[Value]) -> bool {
    events.iter().any(|ev| {
        ev.get("resourceType").and_then(|t| t.as_str()) == Some("NewMessage")
            && ev
                .pointer("/resource/messagetype")
                .and_then(|t| t.as_str())
                .is_some_and(|t| t.eq_ignore_ascii_case("Event/Call"))
    })
}

/// A chat message pushed to us.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushedMessage {
    pub conversation_id: String,
    pub sender_name: String,
    /// Sender MRI, e.g. `8:orgid:<oid>`.
    pub sender_mri: String,
    /// Plain text of the message.
    pub text: String,
    /// Who the message @mentions (MRIs, lowercase).
    pub mentions: Vec<String>,
    /// Sent as Urgent (`properties.importance`): Teams lets it through Do
    /// not disturb.
    pub urgent: bool,
    /// The message's id (for reacting to it from a notification).
    pub message_id: String,
    /// A channel reply: the post it replies to (its thread).
    pub root_id: Option<String>,
    /// When it arrived (`originalarrivaltime`, else `composetime`; ISO
    /// 8601), or "".
    pub time: String,
    /// The message it quotes (the card at the top of a reply); `text` is
    /// without it.
    pub quote: Option<crate::api::messages::Quote>,
    /// The mentions in its text, as the HTML shows them, with their ids.
    pub mention_marks: Vec<crate::teams_mentions::Mark>,
    /// The files it shares (`properties.files`).
    pub files: Vec<crate::api::files::FileAttachment>,
}

/// The MRIs a message mentions, from `properties.mentions` (a JSON array,
/// usually sent as a string holding one).
fn mentions_of(props: Option<&serde_json::Value>) -> Vec<String> {
    let Some(raw) = props.and_then(|p| p.get("mentions")) else {
        return Vec::new();
    };
    let list = match raw {
        serde_json::Value::String(s) => serde_json::from_str(s).unwrap_or_default(),
        v => v.clone(),
    };
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("mri")?.as_str())
        .map(str::to_ascii_lowercase)
        .collect()
}

/// New user messages (text and rich text) in a chat-service event; typing
/// and other control messages, edits and system events are skipped.
fn message_events_in(events: &[Value]) -> Vec<PushedMessage> {
    events
        .iter()
        .filter_map(|ev| {
            if ev.get("resourceType")?.as_str()? != "NewMessage" {
                return None;
            }
            let r = ev.get("resource")?;
            let kind = r.get("messagetype")?.as_str()?;
            if !(kind == "Text" || kind.starts_with("RichText")) {
                return None;
            }
            if r.get("skypeeditedid").is_some()
                || r.get("deletetime").is_some()
                || crate::trait_actions::marked(r.pointer("/properties/edittime"))
                || crate::trait_actions::marked(r.pointer("/properties/deletetime"))
            {
                return None;
            }
            let link = r
                .get("conversationLink")
                .or_else(|| ev.get("resourceLink"))?
                .as_str()?;
            // A channel reply's link names its post too
            // ("…@thread.tacv2;messageid=<post>"); the conversation is the
            // channel.
            let conversation_id = link
                .split("/conversations/")
                .nth(1)?
                .split(['/', ';'])
                .next()?
                .to_string();
            let message_id = r
                .get("id")
                .and_then(|i| i.as_str())
                .unwrap_or_default()
                .to_string();
            let root_id = link
                .split(";messageid=")
                .nth(1)
                .map(|m| m.split('/').next().unwrap_or_default().to_string())
                .filter(|m| !m.is_empty() && *m != message_id);
            let content = r.get("content")?.as_str()?;
            let (quote, unquoted) = crate::api::messages::split_quote(content);
            let text = crate::api::strip_html(&unquoted).trim().to_string();
            let mention_marks = crate::teams_mentions::marks(
                content,
                r.pointer("/properties/mentions")
                    .unwrap_or(&serde_json::Value::Null),
            );
            let sender_mri = r
                .get("from")
                .and_then(|f| f.as_str())
                .and_then(|f| f.rsplit("/contacts/").next())
                .unwrap_or_default()
                .to_string();
            let sender_name = r
                .get("imdisplayname")
                .and_then(|n| n.as_str())
                .unwrap_or_default()
                .to_string();
            let mentions = mentions_of(r.get("properties"));
            let urgent = r
                .pointer("/properties/importance")
                .and_then(|i| i.as_str())
                .is_some_and(|i| i.eq_ignore_ascii_case("urgent"));
            let time = ["originalarrivaltime", "composetime"]
                .iter()
                .find_map(|k| r.get(*k)?.as_str().filter(|t| !t.is_empty()))
                .unwrap_or_default()
                .to_string();
            Some(PushedMessage {
                conversation_id,
                sender_name,
                sender_mri,
                text,
                mentions,
                urgent,
                message_id,
                root_id,
                time,
                quote,
                mention_marks,
                files: r
                    .pointer("/properties/files")
                    .map_or_default(crate::api::files::parse_files),
            })
        })
        .collect()
}

/// A typing change pushed for a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typing {
    pub conversation_id: String,
    /// The typist's display name, if the event carries it.
    pub sender_name: String,
    /// The typist's MRI (`from`), e.g. `8:orgid:<oid>`.
    pub sender_mri: String,
    /// `Control/ClearTyping`: they stopped.
    pub stopped: bool,
}

/// Typing indicators in a chat-service event (`Control/Typing` and
/// `Control/ClearTyping` messages).
fn typing_events_in(events: &[Value]) -> Vec<Typing> {
    events
        .iter()
        .filter_map(|ev| {
            let r = ev.get("resource")?;
            let kind = r.get("messagetype")?.as_str()?;
            let stopped = match kind {
                "Control/Typing" => false,
                "Control/ClearTyping" => true,
                _ => return None,
            };
            let link = r
                .get("conversationLink")
                .or_else(|| ev.get("resourceLink"))?
                .as_str()?;
            let conversation_id = link
                .split("/conversations/")
                .nth(1)?
                .split('/')
                .next()?
                .to_string();
            let sender_name = r
                .get("imdisplayname")
                .and_then(|n| n.as_str())
                .unwrap_or_default()
                .to_string();
            let sender_mri = r
                .get("from")
                .and_then(|f| f.as_str())
                .and_then(|f| f.rsplit("/contacts/").next())
                .unwrap_or_default()
                .to_string();
            Some(Typing {
                conversation_id,
                sender_name,
                sender_mri,
                stopped,
            })
        })
        .collect()
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {

    #[test]
    fn call_activity_is_a_call_event_message() {
        use super::call_activity;
        let started = r#"{"resourceType":"NewMessage","resource":{"messagetype":"Event/Call","content":"<partlist alt=\"\"></partlist>"}}"#;
        assert!(call_activity(started));
        let ended = r#"{"eventMessages":[{"resourceType":"ThreadUpdate","resource":{}},{"resourceType":"NewMessage","resource":{"messagetype":"Event/Call","content":"<ended/>"}}]}"#;
        assert!(call_activity(ended));
        let text =
            r#"{"resourceType":"NewMessage","resource":{"messagetype":"Text","content":"hi"}}"#;
        assert!(!call_activity(text));
        let topic = r#"{"resourceType":"NewMessage","resource":{"messagetype":"ThreadActivity/TopicUpdate"}}"#;
        assert!(!call_activity(topic));
        assert!(!call_activity("not json"));
    }

    #[test]
    fn mentions_and_channel_replies() {
        // Shaped like a real push for an @mention (content trimmed).
        let ev = serde_json::json!({ "eventMessages": [{
            "resourceType": "NewMessage",
            "resource": {
                "id": "1793889790000",
                "messagetype": "RichText/Html",
                "conversationLink": "https://x/v1/users/ME/conversations/19:abc@thread.tacv2;messageid=1793889784763",
                "from": "https://x/v1/users/ME/contacts/8:orgid:them",
                "imdisplayname": "Them",
                "content": "<p>hello <span itemtype=\"http://schema.skype.com/Mention\" itemscope=\"\" itemid=\"0\">OST Test 1</span></p>",
                "properties": { "mentions": "[{\"@type\":\"http://schema.skype.com/Mention\",\"itemid\":0,\"mri\":\"8:orgid:ME-OID\",\"mentionType\":\"person\",\"displayName\":\"OST Test 1\"}]" }
            }
        }]});
        let m = &message_events(&ev.to_string())[0];
        assert_eq!(m.conversation_id, "19:abc@thread.tacv2");
        assert_eq!(m.mentions, vec!["8:orgid:me-oid".to_string()]);
        assert_eq!(m.text, "hello OST Test 1");
        // A reply: its own id, and the post it replies to.
        assert_eq!(m.message_id, "1793889790000");
        assert_eq!(m.root_id.as_deref(), Some("1793889784763"));
        assert!(mentions_of(None).is_empty());
        assert!(mentions_of(Some(&serde_json::json!({ "mentions": "not json" }))).is_empty());
    }

    use super::*;

    #[test]
    fn subscribers_receive_published_events() {
        let mut rx = subscribe();
        publish(EventKind::Chat, "{\"a\":1}".into());
        let ev = rx.try_recv().unwrap();
        assert_eq!(ev.kind, EventKind::Chat);
        assert_eq!(ev.json, "{\"a\":1}");
    }

    #[test]
    fn conversation_ids_from_new_message_and_batches() {
        let one = r#"{"resourceType":"NewMessage","resourceLink":"https://amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19:a_b@unq.gbl.spaces/messages/17","resource":{"conversationLink":"https://amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19:a_b@unq.gbl.spaces","content":"hi"}}"#;
        assert_eq!(conversation_ids(one), vec!["19:a_b@unq.gbl.spaces"]);
        let batch = r#"{"eventMessages":[
            {"resourceType":"NewMessage","resourceLink":"https://x/v1/users/ME/conversations/19:c@thread.v2/messages/1"},
            {"resourceType":"ConversationUpdate","resource":{"id":"19:d@thread.v2"}},
            {"resourceType":"NewMessage","resourceLink":"https://x/v1/users/ME/conversations/19:c@thread.v2/messages/2"}]}"#;
        assert_eq!(
            conversation_ids(batch),
            vec!["19:c@thread.v2", "19:d@thread.v2"]
        );
    }

    #[test]
    fn conversation_ids_skips_typing_indicators() {
        let typing = r#"{"resourceType":"NewMessage","resourceLink":"https://x/v1/users/ME/conversations/19:a@thread.v2/messages/1","resource":{"messagetype":"Control/Typing","content":""}}"#;
        assert!(conversation_ids(typing).is_empty());
        let text = r#"{"resourceType":"NewMessage","resourceLink":"https://x/v1/users/ME/conversations/19:a@thread.v2/messages/2","resource":{"messagetype":"RichText/Html","content":"<p>hi</p>"}}"#;
        assert_eq!(conversation_ids(text), vec!["19:a@thread.v2"]);
    }

    #[test]
    fn message_events_extract_sender_and_text() {
        let m = r#"{"resourceType":"NewMessage","resource":{"messagetype":"RichText/Html","content":"<p>Hi &amp; bye</p>","imdisplayname":"Rudy Example","from":"https://amer.ng.msg.teams.microsoft.com/v1/users/ME/contacts/8:orgid:abc","conversationLink":"https://x/v1/users/ME/conversations/19:a_b@unq.gbl.spaces"}}"#;
        let got = message_events(m);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].text, "Hi & bye");
        assert_eq!(got[0].sender_mri, "8:orgid:abc");
        assert_eq!(got[0].conversation_id, "19:a_b@unq.gbl.spaces");
        assert_eq!(got[0].root_id, None);
        assert_eq!(got[0].time, "");
        let timed = m.replace(
            r#""content""#,
            r#""originalarrivaltime":"2026-12-04T20:00:00.000Z","content""#,
        );
        assert_eq!(message_events(&timed)[0].time, "2026-12-04T20:00:00.000Z");
        let typing = m.replace("RichText/Html", "Control/Typing");
        assert!(message_events(&typing).is_empty());
    }

    #[test]
    fn typing_events_start_and_stop() {
        let start = r#"{"resourceType":"NewMessage","resource":{"messagetype":"Control/Typing","imdisplayname":"Rudy Example","from":"https://x/v1/users/ME/contacts/8:orgid:abc","conversationLink":"https://x/v1/users/ME/conversations/19:a_b@unq.gbl.spaces"}}"#;
        assert_eq!(
            typing_events(start),
            vec![Typing {
                conversation_id: "19:a_b@unq.gbl.spaces".into(),
                sender_name: "Rudy Example".into(),
                sender_mri: "8:orgid:abc".into(),
                stopped: false
            }]
        );
        let stop = start.replace("Control/Typing", "Control/ClearTyping");
        assert!(typing_events(&stop)[0].stopped);
        assert!(typing_events(r#"{"resource":{"messagetype":"RichText/Html"}}"#).is_empty());
    }

    #[test]
    fn conversation_ids_from_thread_updates() {
        let ev = r#"{"resourceType":"ThreadUpdate","resourceLink":"https://x/v1/threads/19:abc_def@unq.gbl.spaces?view=x","resource":{}}"#;
        assert_eq!(
            conversation_ids(ev),
            vec!["19:abc_def@unq.gbl.spaces".to_string()]
        );
    }

    #[test]
    fn unread_ids_only_for_others_new_messages() {
        // Hiding a chat (from any client) pushes conversation updates;
        // they make nothing unread, nor do your own messages.
        let batch = r#"{"eventMessages":[
            {"resourceType":"ConversationUpdate","resource":{"id":"19:hidden@thread.v2"}},
            {"resourceType":"ThreadUpdate","resourceLink":"https://x/v1/threads/19:t@thread.v2"},
            {"resourceType":"NewMessage","resource":{"messagetype":"Control/Typing","from":"https://x/v1/users/ME/contacts/8:orgid:them","conversationLink":"https://x/v1/users/ME/conversations/19:typing@thread.v2"}},
            {"resourceType":"NewMessage","resource":{"messagetype":"RichText/Html","from":"https://x/v1/users/ME/contacts/8:orgid:ME","conversationLink":"https://x/v1/users/ME/conversations/19:mine@thread.v2"}},
            {"resourceType":"NewMessage","resource":{"messagetype":"RichText/Html","from":"https://x/v1/users/ME/contacts/8:orgid:them","conversationLink":"https://x/v1/users/ME/conversations/19:new@thread.v2"}}]}"#;
        assert_eq!(
            unread_conversation_ids(batch, "8:orgid:me"),
            vec!["19:new@thread.v2"]
        );
        // Every one of them still changes the list.
        assert_eq!(conversation_ids(batch).len(), 4);
        assert!(unread_conversation_ids("not json", "8:orgid:me").is_empty());
    }

    #[test]
    fn read_receipts_change_seen_not_unread() {
        // Teams free's read receipt (captured 2026-11-28): a NewMessage
        // "from" the thread itself.
        let ev = r#"{"type":"EventMessage","resourceType":"NewMessage","resource":{"messagetype":"ThreadActivity/MemberConsumptionHorizonUpdate","type":"Message","isactive":false,"from":"https://notifications.skype.net/v1/users/ME/contacts/19:uni01_x@thread.v2","conversationLink":"https://notifications.skype.net/v1/users/ME/conversations/19:uni01_x@thread.v2","content":"{\"user\":\"8:live:.cid.b\",\"consumptionhorizon\":\"1795869453021;1795869470632;242\"}"}}"#;
        assert!(unread_conversation_ids(ev, "8:live:.cid.a").is_empty());
        // The open chat still reloads (its Seen marks).
        assert_eq!(conversation_ids(ev), vec!["19:uni01_x@thread.v2"]);
        assert!(message_events(ev).is_empty());
    }

    #[test]
    fn notification_streams_from_pushes() {
        // The pushes that make a personal account's Activity thread and
        // bring its first item (captured 2026-11-28).
        let thread = r#"{"resourceLink":"https://notifications.skype.net/v1/threads/19:stream01_t3u@thread.v2","resourceType":"ThreadUpdate","resource":{"id":"19:stream01_t3u@thread.v2","properties":{"productContext":"TFL","threadType":"streamofnotifications"}}}"#;
        let conv = r#"{"resourceLink":"https://notifications.skype.net/v1/users/ME/conversations/19:stream01_t3u@thread.v2","resourceType":"ConversationUpdate","resource":{"id":"19:stream01_t3u@thread.v2","threadProperties":{"threadType":"streamofnotifications"}}}"#;
        let item = r#"{"resourceType":"NewMessage","resource":{"messagetype":"Text","from":"https://notifications.skype.net/v1/users/ME/contacts/8:live:.cid.a","conversationLink":"https://notifications.skype.net/v1/users/ME/conversations/19:stream01_t3u@thread.v2","threadtype":"streamofnotifications","properties":{"activity":{"activityType":"reactionInChat"}}}}"#;
        for ev in [thread, conv, item] {
            assert_eq!(
                notification_streams(ev),
                vec!["19:stream01_t3u@thread.v2"],
                "{ev}"
            );
        }
        let chat = r#"{"resourceType":"NewMessage","resource":{"messagetype":"RichText/Html","conversationLink":"https://x/v1/users/ME/conversations/19:uni01_x@thread.v2","threadtype":"chat"}}"#;
        assert!(notification_streams(chat).is_empty());
        assert!(notification_streams("not json").is_empty());
    }

    /// One parse of a push answers every question the free functions do.
    #[test]
    fn a_parsed_push_reads_as_the_free_functions() {
        let batch = r#"{"eventMessages":[
            {"resourceType":"NewMessage","resource":{"messagetype":"Control/Typing","from":"https://x/v1/users/ME/contacts/8:orgid:them","conversationLink":"https://x/v1/users/ME/conversations/19:t@thread.v2"}},
            {"resourceType":"NewMessage","resource":{"id":"5","messagetype":"RichText/Html","content":"<p>hi</p>","from":"https://x/v1/users/ME/contacts/8:orgid:them","conversationLink":"https://x/v1/users/ME/conversations/19:new@thread.v2"}},
            {"resourceType":"NewMessage","resource":{"messagetype":"Event/Call","content":"<ended/>","conversationLink":"https://x/v1/users/ME/conversations/19:new@thread.v2"}}]}"#;
        for json in [
            batch,
            "not json",
            r#"{"eventMessages":"x","resourceType":"NewMessage"}"#,
        ] {
            let push = ChatPush::parse(json);
            assert_eq!(push.conversation_ids(), conversation_ids(json));
            assert_eq!(
                push.unread_conversation_ids("8:orgid:me"),
                unread_conversation_ids(json, "8:orgid:me")
            );
            assert_eq!(push.notification_streams(), notification_streams(json));
            assert_eq!(push.call_activity(), call_activity(json));
            assert_eq!(push.message_events(), message_events(json));
            assert_eq!(push.typing_events(), typing_events(json));
        }
        let push = ChatPush::parse(batch);
        assert!(push.call_activity());
        assert_eq!(push.message_events()[0].text, "hi");
        assert_eq!(push.typing_events().len(), 1);
        assert_eq!(
            push.unread_conversation_ids("8:orgid:me"),
            vec!["19:new@thread.v2"]
        );
        // A non-array `eventMessages` is one event, kept whole.
        let odd = ChatPush::parse(r#"{"eventMessages":"x","resourceType":"NewMessage"}"#);
        assert_eq!(odd.events.len(), 1);
        assert_eq!(odd.events[0]["eventMessages"], "x");
    }

    /// A pushed message shaped as the chat service sends it (content
    /// trimmed): `extra` adds or overrides resource fields.
    fn pushed(conv: &str, id: &str, extra: serde_json::Value) -> serde_json::Value {
        let mut r = serde_json::json!({
            "id": id,
            "clientmessageid": format!("c{id}"),
            "type": "Message",
            "messagetype": "RichText/Html",
            "contenttype": "text",
            "content": "<p>OST perf ping 1795000000000</p>",
            "from": "https://amer.ng.msg.teams.microsoft.com/v1/users/ME/contacts/8:orgid:them",
            "imdisplayname": "OST Test 2",
            "conversationLink": format!("https://amer.ng.msg.teams.microsoft.com/v1/users/ME/conversations/{conv}"),
            "composetime": "2026-12-04T20:00:00.0000000Z",
            "originalarrivaltime": "2026-12-04T20:00:00.0000000Z",
        });
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            if v.is_null() {
                r.as_object_mut().unwrap().remove(&k);
            } else {
                r[k] = v;
            }
        }
        serde_json::json!({ "resourceType": "NewMessage", "resource": r })
    }

    fn batch(events: &[serde_json::Value]) -> String {
        serde_json::json!({ "eventMessages": events }).to_string()
    }

    #[test]
    fn whole_new_messages_are_listed_by_chat() {
        let a = "19:a@thread.v2";
        let push = ChatPush::parse(&batch(&[
            pushed(a, "1795000000001", serde_json::json!({})),
            pushed(
                a,
                "1795000000002",
                serde_json::json!({ "messagetype": "Text" }),
            ),
        ]));
        let w = push.whole_messages();
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].conversation_id, a);
        assert!(w[0].complete);
        let ids: Vec<&str> = w[0]
            .messages
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["1795000000001", "1795000000002"]);
        // A single event (not a batch) and a 1:1 chat.
        let one = pushed(
            "19:x_y@unq.gbl.spaces",
            "1795000000003",
            serde_json::json!({}),
        );
        let w = ChatPush::parse(&one.to_string()).whole_messages();
        assert!(w[0].complete && w[0].messages.len() == 1);
    }

    #[test]
    fn a_whole_pushed_message_reads_as_a_page_message() {
        let ev = pushed("19:a@thread.v2", "1795000000001", serde_json::json!({}));
        let w = ChatPush::parse(&ev.to_string()).whole_messages();
        let v = crate::api::messages::message_view(&w[0].messages[0], "8:orgid:me", "Me").unwrap();
        assert_eq!(v.id, "1795000000001");
        assert_eq!(v.client_message_id, "c1795000000001");
        assert_eq!(v.sender, "OST Test 2");
        assert_eq!(v.sender_mri, "8:orgid:them");
        assert_eq!(v.text, "OST perf ping 1795000000000");
        assert!(!v.mine && !v.deleted && !v.edited);
    }

    #[test]
    fn typing_says_nothing_about_a_chat() {
        let a = "19:a@thread.v2";
        let typing = pushed(
            a,
            "1",
            serde_json::json!({ "messagetype": "Control/Typing", "content": "" }),
        );
        assert!(
            ChatPush::parse(&typing.to_string())
                .whole_messages()
                .is_empty()
        );
        let w = ChatPush::parse(&batch(&[
            typing,
            pushed(a, "1795000000001", serde_json::json!({})),
        ]))
        .whole_messages();
        assert!(w[0].complete && w[0].messages.len() == 1);
    }

    #[test]
    fn anything_but_a_whole_new_message_needs_a_fetch() {
        let a = "19:a@thread.v2";
        let fetch = |ev: serde_json::Value| {
            let w = ChatPush::parse(&ev.to_string()).whole_messages();
            assert_eq!(w.len(), 1, "{ev}");
            assert!(!w[0].complete, "{ev}");
            assert!(w[0].messages.is_empty(), "{ev}");
        };
        // Edits and deletes, both ways the service marks them.
        fetch(pushed(
            a,
            "1795000000001",
            serde_json::json!({ "skypeeditedid": "c1" }),
        ));
        fetch(pushed(
            a,
            "1795000000001",
            serde_json::json!({ "properties": { "edittime": "1795000000500" } }),
        ));
        fetch(pushed(
            a,
            "1795000000001",
            serde_json::json!({ "properties": { "deletetime": "1795000000500" } }),
        ));
        fetch(pushed(
            a,
            "1795000000001",
            serde_json::json!({ "deletetime": "1795000000500" }),
        ));
        // Message updates (reactions) and thread changes.
        let mut update = pushed(
            a,
            "1795000000001",
            serde_json::json!({ "properties": { "emotions": "[]" } }),
        );
        update["resourceType"] = "MessageUpdate".into();
        fetch(update);
        fetch(
            serde_json::json!({ "resourceType": "ThreadUpdate", "resourceLink": format!("https://x/v1/threads/{a}"), "resource": {} }),
        );
        // A read receipt, a card, a call, a system event.
        fetch(pushed(
            a,
            "1795000000001",
            serde_json::json!({ "messagetype": "ThreadActivity/MemberConsumptionHorizonUpdate" }),
        ));
        fetch(pushed(
            a,
            "1795000000001",
            serde_json::json!({ "messagetype": "RichText/Media_Card" }),
        ));
        fetch(pushed(
            a,
            "1795000000001",
            serde_json::json!({ "messagetype": "Event/Call" }),
        ));
        // Without its content, sender, time or a numeric id.
        fetch(pushed(
            a,
            "1795000000001",
            serde_json::json!({ "content": null }),
        ));
        fetch(pushed(
            a,
            "1795000000001",
            serde_json::json!({ "from": null }),
        ));
        fetch(pushed(
            a,
            "1795000000001",
            serde_json::json!({ "composetime": null, "originalarrivaltime": null }),
        ));
        fetch(pushed(a, "", serde_json::json!({})));
        fetch(pushed(a, "abc", serde_json::json!({})));
        // A new message with something else in the same push: shown, and
        // fetched too.
        let w = ChatPush::parse(&batch(&[
            pushed(a, "1795000000001", serde_json::json!({})),
            pushed(
                a,
                "1795000000002",
                serde_json::json!({ "skypeeditedid": "c1" }),
            ),
        ]))
        .whole_messages();
        assert!(!w[0].complete);
        assert_eq!(w[0].messages.len(), 1);
    }

    #[test]
    fn channels_and_streams_are_never_shown_from_a_push() {
        for conv in [
            "19:c@thread.tacv2",
            "19:c@thread.tacv2;messageid=1795000000000",
            "19:c@thread.skype",
            "48:notifications",
        ] {
            let w =
                ChatPush::parse(&pushed(conv, "1795000000001", serde_json::json!({})).to_string())
                    .whole_messages();
            assert!(
                w.iter().all(|w| !w.complete && w.messages.is_empty()),
                "{conv}"
            );
        }
    }

    #[test]
    fn conversation_ids_ignores_unrelated_payloads() {
        assert!(conversation_ids("not json").is_empty());
        assert!(
            conversation_ids(r#"{"resourceType":"UserPresence","resource":{"id":"x"}}"#).is_empty()
        );
    }
}
