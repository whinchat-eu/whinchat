// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Talk polls (the server's `talk-polls` feature).
//!
//! Endpoints (OCS v2): create `POST /ocs/v2.php/apps/spreed/api/v1/poll/{token}`,
//! read `GET .../poll/{token}/{id}`, vote `POST .../poll/{token}/{id}` with
//! `optionIds`, close `DELETE .../poll/{token}/{id}`. A poll shows in the chat
//! as a message whose `{object}` parameter has the type `talk-poll`; the
//! poll's own id is that object's `id`, not the message's. Voting and closing
//! leave a `poll_voted` / `poll_closed` system message behind (public polls
//! only for the first), which is how other people's votes reach us.
//!
//! The options of a Talk poll are named by their position (`0`, `1`, ...),
//! and that is what [`PollOption::id`] holds. Everything the server sends is
//! bounded before it is kept.

use serde::Deserialize;
use serde_json::{Value, json};
use whinchat_protocol::{
    ConversationId, DataCategory, Error, ErrorKind, Event, MessageId, NewPoll, Poll, PollOption,
    Result,
};

use crate::client::{Inner, Req};
use crate::ops::token;
use crate::talk::{ChatMessage, ocs_data};

const POLL: &str = "/ocs/v2.php/apps/spreed/api/v1/poll";
/// The most options read from a server's poll.
const MAX_OPTIONS: usize = 20;
/// The longest question and option read from a server's poll, in characters.
const MAX_TEXT: usize = 1_000;
/// The most polls looked up for one list of messages or one poll of a room.
pub const MAX_LOOKUPS: usize = 20;

/// A poll as the server gives it.
#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    question: String,
    #[serde(default)]
    options: Vec<Value>,
    /// Counts per option: an object keyed `"0"` or `"option-0"`, or a list.
    /// Empty while the results are hidden.
    #[serde(default)]
    votes: Value,
    /// 0 open, 1 closed.
    #[serde(default)]
    status: Value,
    /// 1 voting limited to one option, 0 unlimited, more: that many.
    #[serde(rename = "maxVotes", default)]
    max_votes: Value,
    /// The positions of the options the account voted for.
    #[serde(rename = "votedSelf", default)]
    voted_self: Value,
}

fn clip(s: &str) -> String {
    s.chars().take(MAX_TEXT).collect()
}

/// The count for option `i` out of `votes`.
fn count_of(votes: &Value, i: usize) -> u32 {
    let n = match votes {
        Value::Object(o) => o
            .get(&i.to_string())
            .or_else(|| o.get(&format!("option-{i}"))),
        Value::Array(a) => a.get(i),
        _ => None,
    };
    n.and_then(Value::as_u64)
        .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// The poll from the body of the server's answer.
pub fn parse_poll(body: &[u8]) -> Result<Poll> {
    let raw: Raw = ocs_data(body)?;
    let mine: Vec<u64> = raw
        .voted_self
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect();
    let options: Vec<PollOption> = raw
        .options
        .iter()
        .take(MAX_OPTIONS)
        .enumerate()
        .map(|(i, o)| PollOption {
            id: i.to_string(),
            text: clip(o.as_str().unwrap_or_default()),
            votes: count_of(&raw.votes, i),
            mine: mine.contains(&(i as u64)),
        })
        .collect();
    if options.is_empty() || raw.question.trim().is_empty() {
        return Err(Error::new(
            ErrorKind::Service,
            "The server's answer was not understood",
        ));
    }
    Ok(Poll {
        question: clip(&raw.question),
        options,
        multiple: raw.max_votes.as_i64().is_some_and(|n| n != 1),
        closed: raw.status.as_i64() == Some(1),
    })
}

/// The server's id of the poll a chat message shows or tells about (the
/// parameter of the type `talk-poll`).
#[must_use]
pub fn poll_id_of(m: &ChatMessage) -> Option<i64> {
    m.parameters
        .as_object()?
        .values()
        .filter(|p| p.get("type").and_then(Value::as_str) == Some("talk-poll"))
        .find_map(|p| match p.get("id")? {
            Value::String(s) => s.parse::<i64>().ok(),
            Value::Number(n) => n.as_i64(),
            _ => None,
        })
        .filter(|id| *id > 0)
}

/// The poll behind a bookkeeping message (`poll_voted`, `poll_closed`): its
/// own parameters, or those of the poll message it is about.
#[must_use]
pub fn poll_id_of_change(m: &ChatMessage) -> Option<(i64, i64)> {
    if !matches!(m.system_message.as_str(), "poll_voted" | "poll_closed") {
        return None;
    }
    let parent: ChatMessage = serde_json::from_value(m.parent.clone()).ok()?;
    let id = poll_id_of(m).or_else(|| poll_id_of(&parent))?;
    Some((id, parent.id))
}

impl Inner {
    /// Whether the server's Talk has polls.
    async fn has_polls(&self) -> Result<()> {
        if self.talk_caps().await?.has("talk-polls") {
            Ok(())
        } else {
            Err(Error::new(
                ErrorKind::Unsupported,
                "This server's Talk does not offer: polls",
            ))
        }
    }

    /// The poll with the server's id `id`.
    pub async fn poll_now(&self, t: &str, id: i64) -> Result<Poll> {
        let r = self
            .send(Req::get(
                &format!("{POLL}/{t}/{id}"),
                "messages",
                DataCategory::Messages,
            ))
            .await?
            .ok()?;
        parse_poll(&r.body)
    }

    /// The poll a chat message of this room shows.
    async fn poll_of_message(&self, t: &str, message: &MessageId) -> Result<(i64, Poll)> {
        let n = message
            .0
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "No such message"))?;
        let m = self
            .message_now(t, Some(n))
            .await
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "No such message"))?;
        let id = poll_id_of(&m).ok_or_else(|| Error::new(ErrorKind::NotFound, "No such poll"))?;
        Ok((id, self.poll_now(t, id).await?))
    }

    /// `Backend::create_poll`. The message that shows the poll comes back
    /// through the room's stream like any other message.
    pub async fn create_poll(&self, c: &ConversationId, poll: &NewPoll) -> Result<()> {
        let t = token(c)?;
        if !poll.is_valid() {
            return Err(Error::new(ErrorKind::InvalidInput, "This is not a poll"));
        }
        self.has_polls().await?;
        let options: Vec<&str> = poll.options.iter().map(|o| o.trim()).collect();
        self.send(
            Req::post(&format!("{POLL}/{t}"), "messages", DataCategory::Messages).json(json!({
                "question": poll.question.trim(),
                "options": options,
                // 0 public, 1 hidden until closed. Votes are public: people
                // see who voted what only in the server's own app, not here.
                "resultMode": 0,
                "maxVotes": i32::from(!poll.multiple),
            })),
        )
        .await?
        .ok()?;
        Ok(())
    }

    /// `Backend::vote_poll`.
    pub async fn vote_poll(
        &self,
        c: &ConversationId,
        message: &MessageId,
        options: &[String],
    ) -> Result<()> {
        let t = token(c)?;
        self.has_polls().await?;
        let (id, poll) = self.poll_of_message(t, message).await?;
        if poll.closed {
            return Err(Error::new(ErrorKind::Conflict, "The poll is closed"));
        }
        let mut ids: Vec<usize> = Vec::new();
        for o in options {
            let i = o
                .parse::<usize>()
                .ok()
                .filter(|i| *i < poll.options.len())
                .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "No such option"))?;
            if !ids.contains(&i) {
                ids.push(i);
            }
        }
        if ids.len() > 1 && !poll.multiple {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "The poll takes one answer",
            ));
        }
        self.send(
            Req::post(
                &format!("{POLL}/{t}/{id}"),
                "messages",
                DataCategory::Messages,
            )
            .json(json!({ "optionIds": ids })),
        )
        .await?
        .ok()?;
        Ok(())
    }

    /// `Backend::close_poll`.
    pub async fn close_poll(&self, c: &ConversationId, message: &MessageId) -> Result<()> {
        let t = token(c)?;
        self.has_polls().await?;
        let (id, poll) = self.poll_of_message(t, message).await?;
        if poll.closed {
            return Ok(());
        }
        self.send(Req::delete(
            &format!("{POLL}/{t}/{id}"),
            "messages",
            DataCategory::Messages,
        ))
        .await?
        .ok()?;
        Ok(())
    }

    /// The events for a bookkeeping message about a poll: the poll as it is
    /// now. Nothing when the message is about no poll or it cannot be read.
    pub async fn poll_event(&self, t: &str, m: &ChatMessage) -> Option<Event> {
        let (id, message) = poll_id_of_change(m)?;
        let poll = self.poll_now(t, id).await.ok()?;
        Some(Event::PollChanged {
            conversation: ConversationId(t.to_string()),
            message: MessageId(message.to_string()),
            poll,
        })
    }
}
