//! The room list in pages and the title search against the mock server.

use serde_json::json;
use whinchat_protocol::{Backend, ErrorKind};

use crate::actions_tests::{ALL, CAPS, ROOMS, signed_in};
use crate::mock::{Mock, ocs};

fn rooms(n: usize) -> String {
    let list: Vec<_> = (0..n)
        .map(|i| {
            json!({"token": format!("t{i:04}"), "type": 2, "displayName": format!("Demo Room {i}"),
                   "unreadMessages": 0, "lastActivity": 10_000 - i, "lastMessage": []})
        })
        .collect();
    serde_json::to_string(&list).unwrap()
}

fn mock(n: usize) -> Mock {
    let mock = crate::actions_tests::mock_with(&ALL);
    mock.on("GET", ROOMS, vec![ocs(&rooms(n))]);
    mock
}

#[tokio::test]
async fn the_room_list_comes_in_pages_from_one_answer() {
    let mock = mock(7);
    let (b, me) = signed_in(&mock);
    assert!(b.capabilities().conversation_paging && b.capabilities().conversation_search);
    let p = b.conversations_page(&me, None, 3).await.unwrap();
    assert_eq!(p.conversations[0].title, "Demo Room 0", "newest first");
    let mut seen: Vec<String> = p.conversations.into_iter().map(|c| c.id.0).collect();
    let mut cursor = p.next;
    while let Some(c) = cursor {
        let p = b.conversations_page(&me, Some(&c), 3).await.unwrap();
        seen.extend(p.conversations.into_iter().map(|c| c.id.0));
        cursor = p.next;
    }
    assert_eq!(seen.len(), 7);
    // Talk lists every room in one answer: the next pages cost no request.
    assert_eq!(mock.requests_to(ROOMS).len(), 1);
    assert_eq!(mock.requests_to(CAPS).len(), 1);
    // The first page reads the list again.
    b.conversations_page(&me, None, 3).await.unwrap();
    assert_eq!(mock.requests_to(ROOMS).len(), 2);
}

#[tokio::test]
async fn hostile_cursors_are_refused_without_a_request() {
    let mock = mock(3);
    let (b, me) = signed_in(&mock);
    for bad in ["x", "-1", " 2", &"9".repeat(600)] {
        let e = b.conversations_page(&me, Some(bad), 3).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{bad:?}");
    }
    // Another account is not this one.
    let other = whinchat_protocol::AccountId("bob".into());
    let e = b.conversations_page(&other, None, 3).await.unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
}

#[tokio::test]
async fn the_title_search_covers_rooms_beyond_the_loaded_pages() {
    let mock = mock(300);
    let (b, me) = signed_in(&mock);
    let first = b.conversations_page(&me, None, 50).await.unwrap();
    assert!(
        first
            .conversations
            .iter()
            .all(|c| c.title != "Demo Room 250")
    );
    let found = b.search_conversations(&me, "room 250", 10).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title, "Demo Room 250");
    assert!(
        b.search_conversations(&me, " ", 10)
            .await
            .unwrap()
            .is_empty()
    );
}
