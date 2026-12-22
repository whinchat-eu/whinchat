//! MLS in the rows: a plain text that the service puts into a conversation with an active session
//! is marked "not end-to-end encrypted" (`docs/mls.md`), older history is not, and a conversation
//! of a backend without MLS shows nothing of it.

use super::*;
use crate::core::mls::Mls;

const PLAIN: &str = r#"{"mls":"plain"}"#;

fn on() -> Arc<Mls> {
    let m = Mls::new(None, None, Arc::new(|| {}));
    m.set_enabled(true);
    m
}

fn badge(s: &State, id: &str) -> String {
    s.message_rows()
        .into_iter()
        .find(|r| r.id == id)
        .map(|r| r.pgp_json)
        .unwrap_or_else(|| panic!("no row {id}"))
}

#[test]
fn a_plain_text_during_a_session_is_marked_in_its_row_and_older_history_is_not() {
    for (backend, mls) in [("talk", true), ("corp", false)] {
        let mut s = state();
        let mut meta = AccountMeta::new(backend, "p1");
        s.complete_meta(&mut meta, None, "Demo Alpha");
        let key = meta.id.clone();
        assert!(s.add_slot(meta, account("p1-acct", "Demo Alpha"), all_caps(), sheet()));
        with_convs(&mut s, &key, vec![conv("c1", "Demo Bravo", Some(1))]);
        let ck = conv_key(&key, "c1");
        let (mine, peer) = (on(), on());
        s.set_mls(mine.clone());
        let invite = peer.start(&ck).unwrap();
        s.select(&key, "c1");
        s.set_history(
            &key,
            &ConversationId("c1".into()),
            &[
                msg("c1", "m1", "from before the session", false, 10),
                msg("c1", "m2", &invite, false, 20),
            ],
        );
        // Shown twice (the invitation is read, then the rows are looked at again).
        s.message_rows();
        s.message_rows();
        let accept = mine.accept(&ck).unwrap();
        peer.row_of(&ck, None, &accept, false);
        s.apply_event(&key, Event::Message(msg("c1", "m3", &accept, true, 30)));
        // The service puts in a plain text, with an old time, and the other side writes.
        s.apply_event(&key, Event::Message(msg("c1", "m4", "injected", false, 1)));
        let real = peer.encrypt(&ck, "real").unwrap();
        s.apply_event(&key, Event::Message(msg("c1", "m5", &real, false, 40)));
        assert_eq!(badge(&s, "m4") == PLAIN, mls, "{backend}");
        assert_ne!(badge(&s, "m1"), PLAIN, "{backend}");
        assert_ne!(badge(&s, "m5"), PLAIN, "{backend}");
        if mls {
            assert_eq!(badge(&s, "m5"), r#"{"mls":"text"}"#);
            // An own text that has not gone out yet is not marked.
            s.begin_send(&key, "c1", "being encrypted").unwrap();
            assert!(
                s.message_rows()
                    .iter()
                    .all(|r| r.id == "m4" || r.pgp_json != PLAIN)
            );
        }
    }
}
