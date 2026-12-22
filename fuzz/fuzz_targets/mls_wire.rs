#![no_main]
//! The Whinchat-to-Whinchat encryption (`whinchat_mls`, docs/mls.md): any text as a wire message
//! (it reads back the same after encoding), and any bytes as an invitation, acceptance, message,
//! decline or end fed into an active session. Nothing may panic; a text that comes out is within
//! the limit, and hostile input never makes a session that cannot be rebuilt.
use std::cell::RefCell;

use libfuzzer_sys::fuzz_target;
use whinchat_mls::wire::{self, Kind};
use whinchat_mls::{Event, Identity, MAX_PLAINTEXT, Phase, Session};

struct Pair {
    b_id: Identity,
    b: Session,
}

fn pair() -> Pair {
    let a_id = Identity::generate().unwrap();
    let b_id = Identity::generate().unwrap();
    let (mut a, mut b) = (Session::new(), Session::new());
    let invite = a.invite(&a_id).unwrap();
    b.receive(&invite, false);
    let accept = b.accept(&b_id).unwrap();
    a.receive(&accept, false);
    Pair { b_id, b }
}

thread_local! {
    static PAIR: RefCell<Option<Pair>> = const { RefCell::new(None) };
}

fuzz_target!(|data: &[u8]| {
    if let Some(text) = whinchat_fuzz::text(data)
        && let Some(w) = wire::parse(text)
    {
        assert!(w.payload.len() <= wire::MAX_PAYLOAD);
        assert_eq!(wire::parse(&wire::encode(w.kind, &w.payload)), Some(w));
    }
    let Some((sel, rest)) = data.split_first() else {
        return;
    };
    let kinds = [Kind::Invite, Kind::Accept, Kind::Msg, Kind::Decline, Kind::End];
    let text = wire::encode(kinds[usize::from(*sel) % kinds.len()], rest);
    PAIR.with(|cell| {
        let mut cell = cell.borrow_mut();
        let p = cell.get_or_insert_with(pair);
        for (_, e) in p.b.receive(&text, false) {
            if let Event::Text(t) = e {
                assert!(t.len() <= MAX_PLAINTEXT);
            }
        }
        if p.b.phase() != Phase::Active {
            // Whatever the input did, the session can be started again.
            assert!(p.b.invite(&p.b_id).is_ok() || p.b.phase() == Phase::Active);
            *cell = None;
        }
    });
});
