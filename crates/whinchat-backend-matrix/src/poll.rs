// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Polls on the Matrix wire (MSC3381): reading the events of the stable names (`m.poll.*`) and
//! of the unstable ones (`org.matrix.msc3381.poll.*`), counting the votes by the rules of the
//! proposal, and writing the events. Rooms of the stable room versions do not accept extensible
//! events, so this backend writes the unstable form, which every client that has polls reads.
//!
//! The rules: a poll has up to 20 answers; the latest response of a person counts, unless it
//! is after the end of the poll; a selection that names no answer is dropped, a response is cut
//! to `max_selections`; only the creator ends a poll here (the power levels of the room are not
//! looked at: a poll that someone else ended stays open, the safe side). A poll that hides the
//! results until it ends (`undisclosed`) shows no counts while it is open.

use std::collections::HashMap;

use serde_json::{Value, json};
use whinchat_protocol::{NewPoll, Poll, PollOption};

/// The most answers of a poll (the proposal's limit).
pub const MAX_ANSWERS: usize = 20;
/// The longest question or answer taken over, in characters.
const MAX_TEXT: usize = 500;
/// The most people whose vote is kept for one poll.
const MAX_VOTERS: usize = 10_000;

const START: [&str; 2] = ["m.poll.start", "org.matrix.msc3381.poll.start"];
const RESPONSE: [&str; 2] = ["m.poll.response", "org.matrix.msc3381.poll.response"];
const END: [&str; 2] = ["m.poll.end", "org.matrix.msc3381.poll.end"];

#[must_use]
pub fn is_start(kind: &str) -> bool {
    START.contains(&kind)
}
#[must_use]
pub fn is_response(kind: &str) -> bool {
    RESPONSE.contains(&kind)
}
#[must_use]
pub fn is_end(kind: &str) -> bool {
    END.contains(&kind)
}

/// What a poll start event says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub question: String,
    /// `(id, text)` in the order of the event.
    pub answers: Vec<(String, String)>,
    pub max_selections: usize,
    pub disclosed: bool,
}

fn cut(text: &str) -> String {
    text.chars().take(MAX_TEXT).collect()
}

/// A text block in any of its shapes: a plain string, `[{"body": ...}]`, `{"body": ...}`.
fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(list) => list
            .iter()
            .find_map(|i| i.get("body").and_then(Value::as_str))
            .map(str::to_string),
        Value::Object(_) => v.get("body").and_then(Value::as_str).map(str::to_string),
        _ => None,
    }
    .map(|t| cut(&t))
    .filter(|t| !t.trim().is_empty())
}

fn first_text(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v.get(*k).and_then(text_of))
}

const TEXT_KEYS: [&str; 3] = ["m.text", "org.matrix.msc1767.text", "body"];

/// The poll of a start event's content; `None` when it is no poll or malformed (no question,
/// fewer than two or more than 20 distinct usable answers).
#[must_use]
pub fn parse_start(content: &Value) -> Option<Spec> {
    let block = content
        .get("m.poll")
        .or_else(|| content.get("org.matrix.msc3381.poll.start"))?;
    let question = first_text(block.get("question")?, &TEXT_KEYS)?;
    let mut answers: Vec<(String, String)> = Vec::new();
    for a in block.get("answers")?.as_array()? {
        let id = a
            .get("m.id")
            .or_else(|| a.get("id"))
            .and_then(Value::as_str)
            .filter(|i| !i.is_empty() && i.len() <= 100)?;
        let text = first_text(a, &TEXT_KEYS)?;
        if answers.iter().any(|(i, _)| i == id) {
            continue;
        }
        answers.push((id.to_string(), text));
        if answers.len() > MAX_ANSWERS {
            return None;
        }
    }
    if answers.len() < 2 {
        return None;
    }
    let max = block
        .get("max_selections")
        .and_then(Value::as_u64)
        .map_or(1, |m| usize::try_from(m).unwrap_or(usize::MAX))
        .clamp(1, answers.len());
    let disclosed = !block
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|k| k.ends_with("undisclosed"));
    Some(Spec {
        question,
        answers,
        max_selections: max,
        disclosed,
    })
}

/// The fallback text of a start event (what clients without polls show), if it has one.
#[must_use]
pub fn fallback_text(content: &Value) -> Option<String> {
    first_text(content, &["m.text", "org.matrix.msc1767.text"])
}

/// The ids a response event selects, in either form.
#[must_use]
pub fn parse_response(content: &Value) -> Vec<String> {
    let list = content
        .get("m.selections")
        .or_else(|| content.pointer("/org.matrix.msc3381.poll.response/answers"))
        .or_else(|| content.pointer("/m.poll.response/answers"))
        .and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .take(MAX_ANSWERS * 2)
        .collect()
}

/// The event a response or end event refers to.
#[must_use]
pub fn target_of(content: &Value) -> Option<&str> {
    let rel = content.get("m.relates_to")?;
    if rel.get("rel_type").and_then(Value::as_str) != Some("m.reference") {
        return None;
    }
    rel.get("event_id")
        .and_then(Value::as_str)
        .filter(|i| i.starts_with('$'))
}

/// A poll being counted.
#[derive(Debug, Clone)]
pub struct State {
    pub spec: Spec,
    pub author: String,
    /// Person to (time, event id, selected answer ids).
    votes: HashMap<String, (i64, String, Vec<String>)>,
    ended_at: Option<i64>,
}

impl State {
    #[must_use]
    pub fn new(spec: Spec, author: &str) -> Self {
        Self {
            spec,
            author: author.to_string(),
            votes: HashMap::new(),
            ended_at: None,
        }
    }

    #[must_use]
    pub fn closed(&self) -> bool {
        self.ended_at.is_some()
    }

    /// The event id of the vote `sender` has in, if any.
    #[must_use]
    pub fn vote_of(&self, sender: &str) -> Option<&str> {
        self.votes.get(sender).map(|(_, e, _)| e.as_str())
    }

    fn known(&self, id: &str) -> bool {
        self.spec.answers.iter().any(|(a, _)| a == id)
    }

    /// Takes a response in. Returns whether the counts changed.
    pub fn vote(&mut self, sender: &str, at: i64, event: &str, selected: &[String]) -> bool {
        if self.ended_at.is_some_and(|end| at > end) {
            return false;
        }
        let mut ids: Vec<String> = Vec::new();
        for s in selected {
            if self.known(s) && !ids.contains(s) {
                ids.push(s.clone());
            }
        }
        ids.truncate(self.spec.max_selections);
        if let Some((old_at, old_event, _)) = self.votes.get(sender)
            && (*old_at, old_event.as_str()) >= (at, event)
        {
            return false;
        }
        if !self.votes.contains_key(sender) && self.votes.len() >= MAX_VOTERS {
            return false;
        }
        self.votes
            .insert(sender.to_string(), (at, event.to_string(), ids));
        true
    }

    /// Takes the end of the poll in; only the creator's counts. Returns whether it changed.
    pub fn end(&mut self, sender: &str, at: i64) -> bool {
        if sender != self.author || self.ended_at.is_some() {
            return false;
        }
        self.ended_at = Some(at);
        // Votes that came after the end do not count.
        self.votes.retain(|_, (t, _, _)| *t <= at);
        true
    }

    /// The vote event of `sender` was redacted: it does not count.
    pub fn retract(&mut self, event: &str) -> bool {
        let before = self.votes.len();
        self.votes.retain(|_, (_, e, _)| e != event);
        before != self.votes.len()
    }

    /// The poll as the interface shows it. An open `undisclosed` poll shows no counts, only the
    /// own choice.
    #[must_use]
    pub fn poll(&self, own: &str) -> Poll {
        let show = self.spec.disclosed || self.closed();
        Poll {
            question: self.spec.question.clone(),
            options: self
                .spec
                .answers
                .iter()
                .map(|(id, text)| {
                    let chose = |ids: &Vec<String>| ids.contains(id);
                    PollOption {
                        id: id.clone(),
                        text: text.clone(),
                        votes: if show {
                            u32::try_from(
                                self.votes.values().filter(|(_, _, ids)| chose(ids)).count(),
                            )
                            .unwrap_or(u32::MAX)
                        } else {
                            0
                        },
                        mine: self.votes.get(own).is_some_and(|(_, _, ids)| chose(ids)),
                    }
                })
                .collect(),
            multiple: self.spec.max_selections > 1,
            closed: self.closed(),
        }
    }
}

/// The content of a new poll (disclosed, unstable names), with a plain-text fallback.
#[must_use]
pub fn start_content(poll: &NewPoll) -> Value {
    let answers: Vec<Value> = poll
        .options
        .iter()
        .enumerate()
        .map(|(i, text)| json!({ "id": format!("a{}", i + 1), "org.matrix.msc1767.text": text }))
        .collect();
    let mut fallback = poll.question.clone();
    for (i, o) in poll.options.iter().enumerate() {
        fallback.push_str(&format!("\n{}. {o}", i + 1));
    }
    json!({
        "org.matrix.msc3381.poll.start": {
            "kind": "org.matrix.msc3381.poll.disclosed",
            "max_selections": if poll.multiple { poll.options.len() } else { 1 },
            "question": { "org.matrix.msc1767.text": poll.question },
            "answers": answers,
        },
        "org.matrix.msc1767.text": fallback,
    })
}

/// The content of a response that selects exactly `ids`.
#[must_use]
pub fn response_content(start: &str, ids: &[String]) -> Value {
    json!({
        "org.matrix.msc3381.poll.response": { "answers": ids },
        "m.relates_to": { "rel_type": "m.reference", "event_id": start },
    })
}

/// The content that ends a poll.
#[must_use]
pub fn end_content(start: &str, fallback: &str) -> Value {
    json!({
        "org.matrix.msc3381.poll.end": {},
        "org.matrix.msc1767.text": fallback,
        "m.relates_to": { "rel_type": "m.reference", "event_id": start },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(kind: &str, max: u64) -> Value {
        json!({
            "org.matrix.msc3381.poll.start": {
                "kind": kind, "max_selections": max,
                "question": {"org.matrix.msc1767.text": "Lunch?"},
                "answers": [
                    {"id": "a", "org.matrix.msc1767.text": "Soup"},
                    {"id": "b", "org.matrix.msc1767.text": "Salad"},
                    {"id": "c", "org.matrix.msc1767.text": "Pizza"},
                ],
            },
            "org.matrix.msc1767.text": "Lunch?\n1. Soup\n2. Salad\n3. Pizza",
        })
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn both_spellings_of_a_start_are_read() {
        let spec = parse_start(&start("org.matrix.msc3381.poll.disclosed", 1)).unwrap();
        assert_eq!(spec.question, "Lunch?");
        assert_eq!(spec.answers.len(), 3);
        assert_eq!(spec.answers[1], ("b".to_string(), "Salad".to_string()));
        assert!(spec.disclosed);
        let stable = json!({"m.poll": {
            "kind": "m.undisclosed", "max_selections": 2,
            "question": {"m.text": [{"body": "Stable?"}]},
            "answers": [{"m.id": "x", "m.text": "Yes"}, {"m.id": "y", "m.text": [{"body": "No"}]}],
        }, "m.text": "Stable?"});
        let spec = parse_start(&stable).unwrap();
        assert_eq!(spec.question, "Stable?");
        assert_eq!(spec.max_selections, 2);
        assert!(!spec.disclosed);
        assert_eq!(fallback_text(&stable).as_deref(), Some("Stable?"));
    }

    #[test]
    fn a_malformed_start_is_no_poll() {
        let with = |block: Value| json!({"org.matrix.msc3381.poll.start": block});
        let q = json!({"org.matrix.msc1767.text": "Q"});
        let a = |id: &str| json!({"id": id, "org.matrix.msc1767.text": id});
        for bad in [
            json!(null),
            json!("x"),
            json!({}),
            with(json!(null)),
            with(json!({"question": q, "answers": []})),
            with(json!({"question": q, "answers": [a("a")]})),
            with(json!({"question": q, "answers": [a("a"), a("a")]})),
            with(json!({"question": q, "answers": "ab"})),
            with(
                json!({"question": {"org.matrix.msc1767.text": "  "}, "answers": [a("a"), a("b")]}),
            ),
            with(json!({"answers": [a("a"), a("b")]})),
            with(json!({"question": q, "answers": [a("a"), json!({"id": 3}), a("b")]})),
            with(
                json!({"question": q, "answers": [a("a"), json!({"id": "", "org.matrix.msc1767.text": "x"})]}),
            ),
        ] {
            assert!(parse_start(&bad).is_none(), "{bad}");
        }
        // More than twenty answers is no poll; the limit and an odd maximum are kept in range.
        let many: Vec<Value> = (0..21).map(|i| a(&format!("i{i}"))).collect();
        assert!(parse_start(&with(json!({"question": q, "answers": many}))).is_none());
        let two = vec![a("a"), a("b")];
        for max in [
            json!(0),
            json!(-1),
            json!("x"),
            json!(1_000_000),
            json!(null),
        ] {
            let s = parse_start(&with(
                json!({"question": q, "answers": two, "max_selections": max}),
            ))
            .unwrap();
            assert!((1..=2).contains(&s.max_selections), "{max}");
        }
        // A very long text is cut.
        let long = "x".repeat(10_000);
        let s = parse_start(&with(
            json!({"question": {"org.matrix.msc1767.text": long}, "answers": two}),
        ))
        .unwrap();
        assert_eq!(s.question.chars().count(), MAX_TEXT);
    }

    #[test]
    fn responses_are_read_in_both_forms_and_ignore_nonsense() {
        let un = json!({"org.matrix.msc3381.poll.response": {"answers": ["a", "b"]},
            "m.relates_to": {"rel_type": "m.reference", "event_id": "$p"}});
        assert_eq!(parse_response(&un), ids(&["a", "b"]));
        assert_eq!(target_of(&un), Some("$p"));
        let stable = json!({"m.selections": ["c"], "m.relates_to": {"rel_type": "m.reference", "event_id": "$p"}});
        assert_eq!(parse_response(&stable), ids(&["c"]));
        for bad in [
            json!(null),
            json!({}),
            json!({"m.selections": "a"}),
            json!({"m.selections": [1, null]}),
        ] {
            assert!(parse_response(&bad).is_empty());
        }
        // Not a reference, or not an event id: no target.
        for bad in [
            json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": "$p"}}),
            json!({"m.relates_to": {"rel_type": "m.reference", "event_id": "p"}}),
            json!({"m.relates_to": {"rel_type": "m.reference"}}),
            json!({}),
        ] {
            assert!(target_of(&bad).is_none());
        }
    }

    fn state(kind: &str, max: u64) -> State {
        State::new(
            parse_start(&start(kind, max)).unwrap(),
            "@bob:example.invalid",
        )
    }

    #[test]
    fn the_latest_vote_of_a_person_counts_and_selections_are_checked() {
        let mut s = state("org.matrix.msc3381.poll.disclosed", 1);
        assert!(s.vote("@a:x", 10, "$1", &ids(&["a"])));
        assert!(s.vote("@b:x", 11, "$2", &ids(&["a"])));
        assert!(s.vote("@c:x", 12, "$3", &ids(&["b"])));
        let p = s.poll("@a:x");
        assert_eq!(
            p.options.iter().map(|o| o.votes).collect::<Vec<_>>(),
            [2, 1, 0]
        );
        assert!(p.options[0].mine && !p.options[1].mine);
        assert!(!p.multiple && !p.closed);
        // A change of mind replaces the vote; an older response and a repeat change nothing.
        assert!(s.vote("@a:x", 20, "$4", &ids(&["c"])));
        assert!(!s.vote("@a:x", 15, "$old", &ids(&["b"])));
        assert!(!s.vote("@a:x", 20, "$4", &ids(&["c"])), "applying twice");
        let p = s.poll("@a:x");
        assert_eq!(
            p.options.iter().map(|o| o.votes).collect::<Vec<_>>(),
            [1, 1, 1]
        );
        // More than allowed is cut to the first, an unknown answer is dropped, an empty
        // response withdraws the vote.
        assert!(s.vote("@d:x", 30, "$5", &ids(&["a", "b", "c"])));
        assert_eq!(s.poll("").options[0].votes, 2);
        assert_eq!(s.poll("").options[1].votes, 1);
        assert!(s.vote("@d:x", 31, "$6", &ids(&["nope"])));
        assert_eq!(s.poll("").options.iter().map(|o| o.votes).sum::<u32>(), 3);
        assert!(s.vote("@c:x", 40, "$7", &[]));
        assert_eq!(s.poll("").options[1].votes, 0);
    }

    #[test]
    fn a_multiple_choice_poll_takes_up_to_the_limit() {
        let mut s = state("org.matrix.msc3381.poll.disclosed", 2);
        assert!(s.vote("@a:x", 1, "$1", &ids(&["a", "b", "c", "a"])));
        let p = s.poll("@a:x");
        assert!(p.multiple);
        assert_eq!(
            p.options.iter().map(|o| o.votes).collect::<Vec<_>>(),
            [1, 1, 0]
        );
        assert_eq!(p.options.iter().filter(|o| o.mine).count(), 2);
    }

    #[test]
    fn only_the_creator_ends_a_poll_and_later_votes_do_not_count() {
        let mut s = state("org.matrix.msc3381.poll.disclosed", 1);
        s.vote("@a:x", 10, "$1", &ids(&["a"]));
        assert!(!s.end("@a:x", 20), "someone else cannot end it");
        assert!(!s.closed());
        s.vote("@b:x", 30, "$2", &ids(&["b"]));
        assert!(s.end("@bob:example.invalid", 25));
        assert!(!s.end("@bob:example.invalid", 26), "once");
        assert!(s.closed());
        // The vote at 30 came after the end at 25.
        let p = s.poll("");
        assert!(p.closed);
        assert_eq!(
            p.options.iter().map(|o| o.votes).collect::<Vec<_>>(),
            [1, 0, 0]
        );
        assert!(!s.vote("@c:x", 40, "$3", &ids(&["c"])));
        assert!(
            s.vote("@c:x", 24, "$4", &ids(&["c"])),
            "a vote from before the end counts"
        );
    }

    #[test]
    fn a_hidden_poll_shows_no_counts_until_it_ends_and_a_retracted_vote_is_gone() {
        let mut s = state("org.matrix.msc3381.poll.undisclosed", 1);
        s.vote("@a:x", 10, "$1", &ids(&["a"]));
        s.vote("@b:x", 11, "$2", &ids(&["a"]));
        let p = s.poll("@a:x");
        assert!(p.options.iter().all(|o| o.votes == 0), "hidden while open");
        assert!(p.options[0].mine, "the own choice is shown");
        s.end("@bob:example.invalid", 50);
        assert_eq!(s.poll("@a:x").options[0].votes, 2);
        let mut open = state("org.matrix.msc3381.poll.disclosed", 1);
        open.vote("@a:x", 10, "$1", &ids(&["a"]));
        assert!(open.retract("$1"));
        assert!(!open.retract("$1"));
        assert_eq!(open.poll("").options[0].votes, 0);
    }

    #[test]
    fn the_voters_are_bounded() {
        let mut s = state("org.matrix.msc3381.poll.disclosed", 1);
        for i in 0..(MAX_VOTERS + 50) {
            s.vote(&format!("@u{i}:x"), 1, &format!("${i}"), &ids(&["a"]));
        }
        assert_eq!(s.poll("").options[0].votes as usize, MAX_VOTERS);
    }

    #[test]
    fn what_this_backend_writes_reads_back() {
        let new = NewPoll {
            question: "Where?".into(),
            options: vec!["Park".into(), "Pool".into(), "Pub".into()],
            multiple: true,
        };
        let content = start_content(&new);
        let spec = parse_start(&content).unwrap();
        assert_eq!(spec.question, "Where?");
        assert_eq!(spec.answers.len(), 3);
        assert_eq!(spec.max_selections, 3);
        assert!(spec.disclosed);
        assert!(fallback_text(&content).unwrap().contains("2. Pool"));
        let single = start_content(&NewPoll {
            multiple: false,
            ..new
        });
        assert_eq!(parse_start(&single).unwrap().max_selections, 1);
        let r = response_content("$p", &ids(&["a1"]));
        assert_eq!(parse_response(&r), ids(&["a1"]));
        assert_eq!(target_of(&r), Some("$p"));
        let e = end_content("$p", "done");
        assert_eq!(target_of(&e), Some("$p"));
    }

    #[test]
    fn the_event_types_of_both_spellings_are_known() {
        assert!(is_start("m.poll.start") && is_start("org.matrix.msc3381.poll.start"));
        assert!(is_response("m.poll.response") && is_response("org.matrix.msc3381.poll.response"));
        assert!(is_end("m.poll.end") && is_end("org.matrix.msc3381.poll.end"));
        assert!(!is_start("m.room.message") && !is_end("m.poll.start"));
    }
}
