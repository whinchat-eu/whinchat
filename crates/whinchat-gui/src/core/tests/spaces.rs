//! Spaces: the switcher filters the conversation list, the rooms of a space
//! the account has not joined are listed and joined, and a backend without
//! the capability shows nothing. Synthetic names only.

use serde_json::Value;
use whinchat_protocol::{Space, SpaceChildKind, SpaceRoom};

use super::*;
use crate::core::SpaceCommand;

fn space(id: &str, name: &str, children: &[&str], invited: bool) -> Space {
    Space {
        id: ConversationId(id.into()),
        name: name.into(),
        parents: Vec::new(),
        children: children
            .iter()
            .map(|c| ConversationId((*c).into()))
            .collect(),
        invited,
    }
}

fn room(id: &str, name: &str, joined: bool) -> SpaceRoom {
    SpaceRoom {
        id: ConversationId(id.into()),
        name: name.into(),
        topic: Some("A topic".into()),
        kind: SpaceChildKind::Room,
        joined_members: 4,
        joined,
        suggested: false,
        via: vec!["example.invalid".into()],
    }
}

fn spaces_json(h: &Harness) -> Value {
    serde_json::from_str(&h.core.snapshot().spaces_json).unwrap()
}

async fn rig(name: &str, with_caps: bool) -> (Arc<FakeFactory>, Harness) {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(move |f| {
        f.caps.lock().unwrap().spaces = with_caps;
        *f.spaces.lock().unwrap() = vec![
            space(
                "!top:x.invalid",
                "Demo Top",
                &["c1", "!sub:x.invalid"],
                false,
            ),
            space("!sub:x.invalid", "Demo Sub", &["c2"], false),
            space("!inv:x.invalid", "Demo Invite", &[], true),
        ];
        *f.space_rooms.lock().unwrap() = vec![
            room("c1", "Demo Bravo", true),
            room("!new:x.invalid", "Demo New", false),
        ];
    }));
    let h = start(name, &factory);
    h.ready(&["p1"]).await;
    (factory, h)
}

fn titles(h: &Harness) -> Vec<String> {
    h.core
        .conversation_rows()
        .into_iter()
        .map(|c| c.title)
        .collect()
}

#[tokio::test]
async fn the_switcher_lists_spaces_nested_and_invited_ones() {
    let (_, h) = rig("spaces-list", true).await;
    until_ok("spaces", || {
        h.core.snapshot().spaces_json.contains("Demo Top")
    })
    .await;
    let j = spaces_json(&h);
    assert_eq!(j["available"], true);
    let items = j["spaces"].as_array().unwrap();
    let names: Vec<(&str, u64, bool)> = items
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap(),
                s["depth"].as_u64().unwrap(),
                s["invited"].as_bool().unwrap(),
            )
        })
        .collect();
    // The sub space comes right after its parent and one level in; the invitation is at the top.
    assert_eq!(
        names,
        [
            ("Demo Top", 0, false),
            ("Demo Sub", 1, false),
            ("Demo Invite", 0, true)
        ]
    );
    assert_eq!(j["current"], "");
}

#[tokio::test]
async fn a_space_filters_the_list_and_the_nested_rooms_count() {
    let (_, h) = rig("spaces-filter", true).await;
    until_ok("spaces", || {
        h.core.snapshot().spaces_json.contains("Demo Top")
    })
    .await;
    assert_eq!(titles(&h).len(), 2);
    h.send(Command::Spaces(SpaceCommand::Select {
        account: "corp:p1".into(),
        space: "!sub:x.invalid".into(),
    }));
    until_ok("sub", || titles(&h) == ["Demo Charlie"]).await;
    // The top space lists its own room and, through the sub space, the other one.
    h.send(Command::Spaces(SpaceCommand::Select {
        account: "corp:p1".into(),
        space: "!top:x.invalid".into(),
    }));
    until_ok("top", || titles(&h).len() == 2).await;
    assert_eq!(spaces_json(&h)["current"], "corp:p1|!top:x.invalid");
    // An unknown space and an invitation are not selectable; nothing changes.
    for id in ["!nope:x.invalid", "!inv:x.invalid"] {
        h.send(Command::Spaces(SpaceCommand::Select {
            account: "corp:p1".into(),
            space: id.into(),
        }));
    }
    h.idle().await;
    assert_eq!(spaces_json(&h)["current"], "corp:p1|!top:x.invalid");
    h.send(Command::Spaces(SpaceCommand::Select {
        account: "corp:p1".into(),
        space: String::new(),
    }));
    until_ok("all", || {
        titles(&h).len() == 2 && spaces_json(&h)["current"] == ""
    })
    .await;
}

#[tokio::test]
async fn a_loop_of_spaces_ends() {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        f.caps.lock().unwrap().spaces = true;
        *f.spaces.lock().unwrap() = vec![
            space("!a:x.invalid", "Demo A", &["!b:x.invalid", "c1"], false),
            space("!b:x.invalid", "Demo B", &["!a:x.invalid", "c2"], false),
        ];
    }));
    let h = start("spaces-loop", &factory);
    h.ready(&["p1"]).await;
    until_ok("spaces", || {
        h.core.snapshot().spaces_json.contains("Demo A")
    })
    .await;
    h.send(Command::Spaces(SpaceCommand::Select {
        account: "corp:p1".into(),
        space: "!a:x.invalid".into(),
    }));
    until_ok("both", || titles(&h).len() == 2).await;
    assert_eq!(spaces_json(&h)["spaces"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn the_rooms_not_joined_are_listed_and_joined_through_their_servers() {
    let (factory, h) = rig("spaces-rooms", true).await;
    let f = factory.fake("p1");
    until_ok("spaces", || {
        h.core.snapshot().spaces_json.contains("Demo Top")
    })
    .await;
    h.send(Command::Spaces(SpaceCommand::LoadRooms {
        account: "corp:p1".into(),
        space: "!top:x.invalid".into(),
    }));
    until_ok("rooms", || spaces_json(&h)["rooms"]["state"] == "ready").await;
    let items = spaces_json(&h)["rooms"]["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 2);
    assert_eq!(items[1]["name"], "Demo New");
    assert_eq!(items[1]["joined"], false);
    assert_eq!(items[0]["joined"], true);
    h.send(Command::Spaces(SpaceCommand::Join {
        account: "corp:p1".into(),
        room: "!new:x.invalid".into(),
    }));
    until_ok("joined", || {
        spaces_json(&h)["rooms"]["items"][1]["joined"] == true
    })
    .await;
    assert!(
        f.calls()
            .contains(&"join_space_room !new:x.invalid example.invalid".to_string()),
        "{:?}",
        f.calls()
    );
    h.send(Command::Spaces(SpaceCommand::CloseRooms));
    until_ok("closed", || spaces_json(&h)["rooms"]["state"] == "closed").await;
}

#[tokio::test]
async fn a_failed_join_or_listing_shows_an_error_and_changes_nothing() {
    let (factory, h) = rig("spaces-fail", true).await;
    let f = factory.fake("p1");
    until_ok("spaces", || {
        h.core.snapshot().spaces_json.contains("Demo Top")
    })
    .await;
    *f.verification_error.lock().unwrap() = Some(ErrorKind::PermissionDenied);
    h.send(Command::Spaces(SpaceCommand::LoadRooms {
        account: "corp:p1".into(),
        space: "!top:x.invalid".into(),
    }));
    until_ok("failed", || spaces_json(&h)["rooms"]["state"] == "failed").await;
    assert_ne!(spaces_json(&h)["rooms"]["error"], "");
    *f.verification_error.lock().unwrap() = None;
    h.send(Command::Spaces(SpaceCommand::LoadRooms {
        account: "corp:p1".into(),
        space: "!top:x.invalid".into(),
    }));
    until_ok("ready", || spaces_json(&h)["rooms"]["state"] == "ready").await;
    *f.verification_error.lock().unwrap() = Some(ErrorKind::PermissionDenied);
    h.send(Command::Spaces(SpaceCommand::Join {
        account: "corp:p1".into(),
        room: "!new:x.invalid".into(),
    }));
    until_ok("join failed", || spaces_json(&h)["rooms"]["error"] != "").await;
    assert_eq!(spaces_json(&h)["rooms"]["items"][1]["joined"], false);
}

#[tokio::test]
async fn a_backend_without_the_capability_shows_no_spaces_and_is_never_asked() {
    let (factory, h) = rig("spaces-off", false).await;
    let f = factory.fake("p1");
    h.idle().await;
    assert_eq!(spaces_json(&h)["available"], false);
    assert!(!f.calls().iter().any(|c| c.starts_with("list_spaces")));
    // The commands do nothing either.
    h.send(Command::Spaces(SpaceCommand::LoadRooms {
        account: "corp:p1".into(),
        space: "!top:x.invalid".into(),
    }));
    until_ok("refused", || spaces_json(&h)["rooms"]["state"] == "failed").await;
    h.send(Command::Spaces(SpaceCommand::Join {
        account: "corp:p1".into(),
        room: "!new:x.invalid".into(),
    }));
    h.idle().await;
    assert!(!f.calls().iter().any(|c| c.starts_with("join_space_room")));
    assert!(!f.calls().iter().any(|c| c.starts_with("space_hierarchy")));
    assert_eq!(titles(&h).len(), 2);
}

/// The unread number of the first space in the switcher.
fn top_unread(h: &Harness) -> u64 {
    spaces_json(h)["spaces"][0]["unread"].as_u64().unwrap()
}

#[tokio::test]
async fn a_space_counts_unread_as_the_account_does() {
    use crate::core::ComfortCommand;
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        f.caps.lock().unwrap().spaces = true;
        *f.spaces.lock().unwrap() = vec![space("!top:x.invalid", "Demo Top", &["c1", "c2"], false)];
    }));
    let h = start_with("spaces-unread", &factory, |config, _| {
        config.key_store = Some(Arc::new(crate::core::cache::MemoryKeyStore::default()));
    });
    h.ready(&["p1"]).await;
    until_ok("spaces", || {
        h.core.snapshot().spaces_json.contains("Demo Top")
    })
    .await;
    assert_eq!(top_unread(&h), 0);
    let comfort =
        |c: &str, cmd: fn(String) -> ComfortCommand| h.send(Command::Comfort(cmd(c.into())));
    // Marked as unread counts one, as it does in the account's badge.
    comfort("c1", |conversation| ComfortCommand::MarkUnread {
        account: "corp:p1".into(),
        conversation,
        unread: true,
    });
    until_ok("marked", || top_unread(&h) == 1).await;
    // Muted on this device, it counts nothing in either.
    comfort("c1", |conversation| ComfortCommand::Mute {
        account: "corp:p1".into(),
        conversation,
        how: "8h".into(),
    });
    until_ok("muted", || top_unread(&h) == 0).await;
}
