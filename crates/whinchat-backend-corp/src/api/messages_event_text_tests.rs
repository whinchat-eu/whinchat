// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! A chat's system rows (`event_text`, `backroom_event_text`) as Teams
//! words them, for every kind of event and count of people: who was added
//! or removed (by whom, with shared history or not, in a meeting chat or
//! not), names and pictures changed, people joining or leaving, layout,
//! apps, recordings and meeting chat settings.

use super::*;

fn name(m: &str) -> String {
    match m {
        "8:orgid:a" => "Ann",
        "8:orgid:b" => "Bo",
        "8:orgid:c" => "Cy",
        "8:orgid:d" => "Di",
        "28:bot" => "Bot",
        other => other,
    }
    .to_string()
}

fn ev(kind: &str, actor: &str, targets: &[&str]) -> ChatEvent {
    ChatEvent {
        kind: kind.into(),
        actor: actor.into(),
        targets: targets
            .iter()
            .map(std::string::ToString::to_string)
            .collect(),
        ..Default::default()
    }
}

fn text(e: &ChatEvent, meeting: bool) -> String {
    event_text(e, &name, meeting)
}

#[test]
fn people_added_with_and_without_shared_history() {
    let a = "8:orgid:a";
    for meeting in [false, true] {
        assert_eq!(
            text(&ev("AddMember", a, &["8:orgid:b"]), meeting),
            "Ann added Bo to the chat."
        );
        assert_eq!(
            text(&ev("AddMember", a, &["8:orgid:b", "8:orgid:c"]), meeting),
            "Ann added Bo and Cy to the chat."
        );
        assert_eq!(
            text(
                &ev("AddMember", a, &["8:orgid:b", "8:orgid:c", "8:orgid:d"]),
                meeting
            ),
            "Ann added Bo and 2 others to the chat."
        );
        let shared = |targets: &[&str]| ChatEvent {
            history_days: Some(7),
            ..ev("AddMember", a, targets)
        };
        assert_eq!(
            text(&shared(&["8:orgid:b"]), meeting),
            "Ann added Bo to the chat and shared chat history from the past 7 days."
        );
        assert_eq!(
            text(&shared(&["8:orgid:b", "8:orgid:c"]), meeting),
            "Ann added Bo and Cy to the chat and shared chat history from the past 7 days."
        );
        assert_eq!(
            text(&shared(&["8:orgid:b", "8:orgid:c", "8:orgid:d"]), meeting),
            "Ann added Bo and 2 others to the chat and shared chat history from the past 7 days."
        );
    }
}

#[test]
fn people_leaving_and_removed() {
    let a = "8:orgid:a";
    for meeting in [false, true] {
        assert_eq!(
            text(&ev("DeleteMember", a, &[a]), meeting),
            "Ann left the chat."
        );
        assert_eq!(
            text(&ev("DeleteMember", a, &["8:orgid:b"]), meeting),
            "Ann removed Bo from the chat."
        );
        assert_eq!(
            text(&ev("DeleteMember", a, &["8:orgid:b", "8:orgid:c"]), meeting),
            "Ann removed Bo and Cy from the chat."
        );
        assert_eq!(
            text(
                &ev("DeleteMember", a, &["8:orgid:b", "8:orgid:c", "8:orgid:d"]),
                meeting
            ),
            "Ann removed Bo and 2 others from the chat."
        );
    }
    // Removed by the service (not a person): nobody named as remover.
    assert_eq!(
        text(&ev("DeleteMember", "28:bot", &["8:orgid:b"]), false),
        "Bo was removed from the chat."
    );
    assert_eq!(
        text(
            &ev("DeleteMember", "28:bot", &["8:orgid:b", "8:orgid:c"]),
            false
        ),
        "Bo and Cy were removed from the chat."
    );
    assert_eq!(
        text(
            &ev(
                "DeleteMember",
                "28:bot",
                &["8:orgid:b", "8:orgid:c", "8:orgid:d"]
            ),
            false
        ),
        "Bo and 2 others were removed from the chat."
    );
    // Their access ended (a meeting chat: they left it).
    let left = ev("MemberLeft", "", &["8:orgid:b", "8:orgid:c"]);
    assert_eq!(text(&left, true), "Bo and Cy left the chat.");
    assert_eq!(
        text(&left, false),
        "Bo and Cy no longer have access to the chat."
    );
    assert_eq!(
        text(&ev("MemberLeft", "", &["8:orgid:b"]), false),
        "Bo no longer has access to the chat."
    );
}

#[test]
fn names_pictures_and_layout() {
    let a = "8:orgid:a";
    let topic = |v: &str| ChatEvent {
        value: v.into(),
        ..ev("TopicUpdate", a, &[])
    };
    assert_eq!(
        text(&topic(""), false),
        "Ann removed the group name for this conversation."
    );
    assert_eq!(
        text(&topic("Crew"), false),
        "Ann changed the group name to Crew."
    );
    assert_eq!(text(&topic("Sync"), true), "Ann named the meeting Sync.");
    assert_eq!(
        text(&ev("PictureUpdate", a, &[]), false),
        "Ann changed the group profile picture."
    );
    let renamed = ChatEvent {
        value: "Annie".into(),
        ..ev("MemberRenamed", a, &[])
    };
    assert_eq!(
        text(&renamed, false),
        "Ann changed their display name to Annie."
    );
    let layout = |v: &str| ChatEvent {
        value: v.into(),
        ..ev("ModalityUpdate", a, &[])
    };
    assert_eq!(
        text(&layout("Conversational"), false),
        "The layout was changed to threads."
    );
    assert_eq!(
        text(&layout("Posts"), false),
        "The layout was changed to posts."
    );
}

#[test]
fn joining_and_the_lobby() {
    let three = ["8:orgid:b", "8:orgid:c", "8:orgid:d"];
    assert_eq!(
        text(&ev("MemberJoined", "", &["8:orgid:b"]), true),
        "Bo was invited to the meeting."
    );
    assert_eq!(
        text(&ev("MemberJoined", "", &three[..2]), true),
        "Bo and Cy were invited to the meeting."
    );
    assert_eq!(
        text(&ev("MemberJoined", "", &three), true),
        "Bo and 2 others were invited to the meeting."
    );
    assert_eq!(
        text(&ev("MemberJoined", "", &three[..2]), false),
        "Bo and Cy joined the conversation."
    );
    assert_eq!(
        text(&ev("SelfJoined", "8:orgid:b", &["8:orgid:b"]), false),
        "Bo joined the conversation."
    );
    assert_eq!(
        text(&ev("LobbyJoined", "", &["8:orgid:b"]), true),
        "Bo is in the lobby."
    );
    assert_eq!(
        text(&ev("LobbyJoined", "", &three), true),
        "Bo and 2 others are in the lobby."
    );
}

#[test]
fn apps_notes_and_recordings() {
    let a = "8:orgid:a";
    let valued = |kind: &str, actor: &str, v: &str| ChatEvent {
        value: v.into(),
        ..ev(kind, actor, &[])
    };
    assert_eq!(
        text(&valued("AddCustomApp", a, "Polls"), false),
        "Ann added Polls here."
    );
    assert_eq!(
        text(&valued("DeleteCustomApp", a, "Polls"), false),
        "Ann removed Polls from the chat."
    );
    assert_eq!(
        text(&valued("AgentAdded", "", "Facilitator"), false),
        "Facilitator has been added to the channel."
    );
    assert_eq!(
        text(&ev("NotesCreated", a, &[]), false),
        "Notes have been created in this chat."
    );
    assert_eq!(text(&ev("Transcript", a, &[]), true), "Transcript");
    assert_eq!(
        text(&valued("RecordingStarted", a, "auto"), true),
        "Recording started automatically per the organizer's setting."
    );
    assert_eq!(
        text(&ev("RecordingStarted", "", &[]), true),
        "Recording has started"
    );
    assert_eq!(
        text(&ev("RecordingStarted", a, &[]), true),
        "Ann started recording."
    );
    assert_eq!(
        text(&ev("RecordingStopped", "", &[]), true),
        "Recording stopped."
    );
    assert_eq!(
        text(&ev("RecordingStopped", a, &[]), true),
        "Ann stopped recording."
    );
    assert_eq!(
        text(&ev("RecordingSaved", "", &[]), true),
        "Recording has been saved to OneDrive"
    );
    assert_eq!(
        text(&valued("RecordingSaved", a, "30"), true),
        "Recording has been saved to Ann's OneDrive and will expire in 30 days."
    );
    assert_eq!(
        text(&valued("MeetingPolicyUpdated", a, "ChatDisabled"), true),
        "Chat has been turned off for this meeting."
    );
    assert_eq!(text(&ev("SomethingNew", a, &[]), false), "");
}

/// A meeting's or event's group chat (its backroom): who joined, as Teams
/// words it for one, two or more people, by themselves or added with the
/// one who added them.
#[test]
fn backroom_rows_for_every_count() {
    let t = "Launch";
    let joined = ev("SelfJoined", "8:orgid:a", &["8:orgid:a"]);
    assert_eq!(
        backroom_event_text(&joined, &name, "meeting", t).unwrap(),
        "Ann joined the Planning Group: Launch for organizers, presenters, and people helping with the meeting."
    );
    let with = |targets: &[&str]| ChatEvent {
        actor_added: true,
        ..ev("AddMember", "8:orgid:a", targets)
    };
    assert_eq!(
        backroom_event_text(&with(&["8:orgid:b"]), &name, "event", t).unwrap(),
        "Ann and Bo joined the Event Group Chat: Launch for organizers, presenters, and people helping with the event."
    );
    assert_eq!(
        backroom_event_text(&with(&["8:orgid:b", "8:orgid:c"]), &name, "event", t).unwrap(),
        "Ann and Bo and Cy joined the Event Group Chat: Launch for organizers, presenters, and people helping with the event."
    );
    assert_eq!(
        backroom_event_text(&with(&["8:orgid:b", "8:orgid:c"]), &name, "meeting", t).unwrap(),
        "Ann and Bo and Cy joined the Planning Group: Launch for organizers, presenters, and people helping with the meeting."
    );
    assert_eq!(
        backroom_event_text(
            &with(&["8:orgid:b", "8:orgid:c", "8:orgid:d"]),
            &name,
            "meeting",
            t
        )
        .unwrap(),
        "Ann and Bo and 2 others joined the Planning Group: Launch for organizers, presenters, and people helping with the meeting."
    );
    // Nobody added, or not an add: not a backroom row.
    assert_eq!(backroom_event_text(&with(&[]), &name, "meeting", t), None);
    assert_eq!(
        backroom_event_text(&ev("TopicUpdate", "8:orgid:a", &[]), &name, "meeting", t),
        None
    );
}
