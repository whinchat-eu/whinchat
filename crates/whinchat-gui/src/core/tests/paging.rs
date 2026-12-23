//! The conversation list in pages and the title search over all conversations: the state's
//! merging, and the core against a fake backend with and without the capabilities.

use super::*;
use whinchat_protocol::ConversationPage;

fn page(ids: &[&str], next: Option<&str>) -> ConversationPage {
    ConversationPage {
        conversations: ids.iter().map(|i| conv(i, i, None)).collect(),
        next: next.map(str::to_string),
    }
}

fn ids(s: &State, key: &str) -> Vec<String> {
    s.slot(key)
        .unwrap()
        .conversations
        .iter()
        .map(|c| c.id.0.clone())
        .collect()
}

#[test]
fn pages_add_up_and_a_reload_keeps_what_was_scrolled_to() {
    let mut s = state();
    let k = add(&mut s, "p1", "Demo Alpha");
    s.set_conversation_page(&k, true, page(&["a", "b"], Some("2")));
    assert_eq!(s.more_cursor(&k).as_deref(), Some("2"));
    assert!(s.conversations_more());
    // The list moved: "b" comes again on the next page and is not doubled.
    s.set_conversation_page(&k, false, page(&["b", "c", "d"], Some("5")));
    assert_eq!(ids(&s, &k), ["a", "b", "c", "d"]);
    // A reload of the first page ("x" is new): the rest stays, the cursor too.
    s.set_conversation_page(&k, true, page(&["x", "a"], Some("2")));
    assert_eq!(ids(&s, &k), ["x", "a", "c", "d"]);
    assert_eq!(s.more_cursor(&k).as_deref(), Some("5"));
    s.set_conversation_page(&k, false, page(&["e"], None));
    assert_eq!(s.more_cursor(&k), None);
    assert!(!s.conversations_more());
    // A reload without more loaded takes the new cursor.
    let k2 = add(&mut s, "p2", "Demo Beta");
    s.set_conversation_page(&k2, true, page(&["a", "b"], None));
    s.set_conversation_page(&k2, true, page(&["a", "b"], Some("2")));
    assert_eq!(s.more_cursor(&k2).as_deref(), Some("2"));
    s.drop_more_cursor(&k2);
    assert_eq!(s.accounts_with_more(), Vec::<String>::new());
    // The cache of an offline start is longer than the first page: the pages go on from it.
    let k3 = add(&mut s, "p3", "Demo Gamma");
    s.set_cached_conversations(
        &k3,
        (0..80).map(|i| conv(&format!("o{i}"), "o", None)).collect(),
    );
    s.set_conversation_page(&k3, true, page(&["a", "b"], Some("2")));
    assert_eq!(s.more_cursor(&k3).as_deref(), Some("2"));
    // A reload after the end was reached promises nothing more.
    s.set_conversation_page(&k3, false, page(&["c"], None));
    s.set_conversation_page(&k3, true, page(&["a", "b"], Some("2")));
    assert_eq!(s.more_cursor(&k3), None);
}

#[test]
fn the_title_search_merges_what_the_services_found() {
    let mut s = state();
    let k = add(&mut s, "p1", "Demo Alpha");
    s.set_conversations(
        &k,
        vec![
            conv("a", "Garden club", Some(5)),
            conv("b", "Chess", Some(4)),
        ],
    );
    s.begin_conv_search("garden", std::slice::from_ref(&k));
    let j: serde_json::Value = serde_json::from_str(&s.conv_search_json()).unwrap();
    assert_eq!(j["running"], true);
    assert_eq!(j["asked"], true);
    assert_eq!(j["hits"].as_array().unwrap().len(), 1);
    assert_eq!(j["hits"][0]["fromServer"], false);
    // An answer to another query is dropped.
    s.conv_search_found(&k, "other", vec![conv("z", "Garden z", None)], true);
    assert_eq!(ids(&s, &k), ["a", "b"]);
    s.conv_search_found(
        &k,
        "garden",
        vec![
            conv("a", "Garden club", Some(5)),
            conv("g", "Garden old", Some(1)),
        ],
        false,
    );
    assert_eq!(ids(&s, &k), ["a", "b", "g"], "the find joins the list");
    let j: serde_json::Value = serde_json::from_str(&s.conv_search_json()).unwrap();
    assert_eq!(j["running"], false);
    let got: Vec<(&str, bool)> = j["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| (h["convId"].as_str().unwrap(), h["fromServer"] == true))
        .collect();
    assert_eq!(
        got,
        [("g", true), ("a", false)],
        "only the new find is from the server"
    );
    assert_eq!(
        j["narrow"], false,
        "an answer to another query does not count"
    );
    s.begin_conv_search("", &[]);
    assert_eq!(s.conv_search_json(), "");
}

#[test]
fn a_failed_service_search_is_not_shown_as_no_hits() {
    let mut s = state();
    let k = add(&mut s, "p1", "Demo Alpha");
    s.set_conversations(&k, vec![conv("a", "Chess", Some(5))]);
    s.begin_conv_search("garden", std::slice::from_ref(&k));
    // An error for an older query is dropped like its answer.
    s.conv_search_failed(&k, "other");
    let j: serde_json::Value = serde_json::from_str(&s.conv_search_json()).unwrap();
    assert_eq!(j["running"], true);
    s.conv_search_failed(&k, "garden");
    let j: serde_json::Value = serde_json::from_str(&s.conv_search_json()).unwrap();
    assert_eq!(j["running"], false);
    assert_eq!(j["failed"], serde_json::json!(["Demo Alpha"]));
    // A new search starts without the old failure.
    s.begin_conv_search("garden", std::slice::from_ref(&k));
    let j: serde_json::Value = serde_json::from_str(&s.conv_search_json()).unwrap();
    assert_eq!(j["failed"], serde_json::json!([]));
}

fn many(n: usize) -> Vec<Conversation> {
    (0..n)
        .map(|i| {
            conv(
                &format!("m{i:03}"),
                &format!("Demo Room {i}"),
                Some(1_000_000 - i64::try_from(i).unwrap()),
            )
        })
        .collect()
}

fn paging_factory(paging: bool) -> Arc<FakeFactory> {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(move |f: &Fake| {
        *f.convs.lock().unwrap() = many(120);
        let mut caps = all_caps();
        caps.conversation_paging = paging;
        caps.conversation_search = paging;
        *f.caps.lock().unwrap() = caps;
    }));
    factory
}

#[tokio::test]
async fn the_list_loads_in_pages_on_scroll_and_never_in_a_burst() {
    let factory = paging_factory(true);
    let h = start("paging", &factory);
    h.ready(&["p1"]).await;
    until_ok("first page", || h.core.conversation_rows().len() == 50).await;
    assert!(h.core.snapshot().conversations_more);
    let fake = factory.fake("p1");
    assert!(fake.calls().iter().any(|c| c == "page - 50"));
    assert!(!fake.calls().iter().any(|c| c.starts_with("conversations ")));
    // Scrolled to the end: the next page, and the one after, then the list ends.
    h.send(Command::LoadMoreConversations);
    until_ok("second page", || h.core.conversation_rows().len() >= 100).await;
    h.send(Command::LoadMoreConversations);
    until_ok("all", || h.core.conversation_rows().len() == 120).await;
    until_ok("end", || !h.core.snapshot().conversations_more).await;
    let rows = h.core.conversation_rows();
    let mut keys: Vec<&str> = rows.iter().map(|r| r.key.as_str()).collect();
    keys.dedup();
    assert_eq!(keys.len(), 120, "no conversation twice");
    // Nothing more to ask for: a further scroll sends nothing.
    let pages = || {
        fake.calls()
            .iter()
            .filter(|c| c.starts_with("page "))
            .count()
    };
    let before = pages();
    h.send(Command::LoadMoreConversations);
    h.idle().await;
    assert_eq!(pages(), before);
    // A reload (a new conversation came in) asks for the first page only and keeps the rest.
    fake.emit(Event::Message(msg("new1", "n1", "new", false, 2_000_000)));
    until_ok("reloaded", || pages() > before).await;
    h.idle().await;
    assert!(h.core.conversation_rows().len() >= 120);
}

#[tokio::test]
async fn a_backend_without_paging_keeps_the_old_list() {
    let factory = paging_factory(false);
    let h = start("no-paging", &factory);
    h.ready(&["p1"]).await;
    until_ok("list", || !h.core.conversation_rows().is_empty()).await;
    let s = h.core.snapshot();
    assert!(!s.conversations_more, "no false promise of more");
    h.send(Command::LoadMoreConversations);
    h.send(Command::SearchConversationsOnServer("room 7".into()));
    let s = h.until("search", |s| !s.conv_search_json.is_empty()).await;
    h.idle().await;
    let calls = factory.fake("p1").calls();
    assert!(calls.iter().any(|c| c == "conversations 50"));
    assert!(!calls.iter().any(|c| c.starts_with("page ")));
    assert!(!calls.iter().any(|c| c.starts_with("search_conversations")));
    let j: serde_json::Value = serde_json::from_str(&s.conv_search_json).unwrap();
    assert_eq!(j["server"], false);
    assert_eq!(j["asked"], false);
}

#[tokio::test]
async fn the_server_search_finds_what_is_not_loaded_and_only_on_demand() {
    let factory = paging_factory(true);
    let h = start("conv-search", &factory);
    h.ready(&["p1"]).await;
    until_ok("first page", || h.core.conversation_rows().len() == 50).await;
    let fake = factory.fake("p1");
    // The search field: the loaded titles only, nothing goes to the service.
    h.send(Command::Search {
        query: "room 11".into(),
        filters: String::new(),
    });
    let s = h
        .until("local hits", |s| !s.conv_search_json.is_empty())
        .await;
    let j: serde_json::Value = serde_json::from_str(&s.conv_search_json).unwrap();
    assert_eq!(j["server"], true);
    assert!(
        !fake
            .calls()
            .iter()
            .any(|c| c.starts_with("search_conversations"))
    );
    // "Room 110" is not loaded; the service finds it on demand, and it opens like the others.
    h.send(Command::SearchConversationsOnServer("room 110".into()));
    let s = h
        .until("server hits", |s| {
            serde_json::from_str::<serde_json::Value>(&s.conv_search_json)
                .is_ok_and(|j| j["running"] == false && j["asked"] == true)
        })
        .await;
    let j: serde_json::Value = serde_json::from_str(&s.conv_search_json).unwrap();
    let hit = &j["hits"].as_array().unwrap()[0];
    assert_eq!(
        (hit["convId"].as_str(), hit["fromServer"].as_bool()),
        (Some("m110"), Some(true))
    );
    assert!(
        h.core
            .conversation_rows()
            .iter()
            .any(|r| r.conv_id == "m110")
    );
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.starts_with("search_conversations"))
            .count(),
        1
    );
    assert_eq!(j["narrow"], false);
    // A query that the service has more hits for than it gives: the person is told to type more.
    h.send(Command::SearchConversationsOnServer("room".into()));
    h.until("narrow", |s| {
        serde_json::from_str::<serde_json::Value>(&s.conv_search_json)
            .is_ok_and(|j| j["running"] == false && j["narrow"] == true)
    })
    .await;
    // Too short a query asks nobody; clearing ends it; the lock blanks it.
    h.send(Command::SearchConversationsOnServer("ro".into()));
    h.until("cleared", |s| s.conv_search_json.is_empty()).await;
    h.send(Command::SearchConversationsOnServer("room 110".into()));
    h.until("again", |s| !s.conv_search_json.is_empty()).await;
    h.send(Command::ClearSearch);
    h.until("cleared again", |s| s.conv_search_json.is_empty())
        .await;
}

#[tokio::test]
async fn a_failed_server_search_says_so() {
    let factory = paging_factory(true);
    let h = start("conv-search-fail", &factory);
    h.ready(&["p1"]).await;
    until_ok("first page", || h.core.conversation_rows().len() == 50).await;
    *factory.fake("p1").search_error.lock().unwrap() = Some(ErrorKind::Network);
    h.send(Command::SearchConversationsOnServer("room 110".into()));
    let s = h
        .until("failed", |s| {
            serde_json::from_str::<serde_json::Value>(&s.conv_search_json)
                .is_ok_and(|j| j["running"] == false && j["asked"] == true)
        })
        .await;
    let j: serde_json::Value = serde_json::from_str(&s.conv_search_json).unwrap();
    assert_eq!(j["failed"].as_array().map(Vec::len), Some(1), "{j}");
}
