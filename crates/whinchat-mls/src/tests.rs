//! Two in-process clients over a fake transport: the conversation is a list of wire texts in
//! server order, and each client reads it in that order (or in an order the test chooses).

use crate::session::{Broken, Event, Identity, Phase, RENEW_AFTER, Session, Unreadable};
use crate::wire;

struct Client {
    id: Identity,
    s: Session,
}

impl Client {
    fn new() -> Self {
        Self {
            id: Identity::generate().unwrap(),
            s: Session::new(),
        }
    }

    fn got(&mut self, text: &str) -> Vec<Event> {
        self.s
            .receive(text, false)
            .into_iter()
            .map(|(_, e)| e)
            .collect()
    }

    fn one(&mut self, text: &str) -> Event {
        let mut e = self.got(text);
        assert_eq!(e.len(), 1, "{e:?}");
        e.remove(0)
    }

    fn send(&mut self, text: &str) -> String {
        self.s.encrypt(&self.id, text).unwrap()
    }
}

fn text(s: &str) -> Event {
    Event::Text(s.into())
}

/// A and B with an active session (A invited, B accepted).
fn pair() -> (Client, Client) {
    let (mut a, mut b) = (Client::new(), Client::new());
    let invite = a.s.invite(&a.id).unwrap();
    assert_eq!(a.s.phase(), Phase::Inviting);
    assert_eq!(b.one(&invite), Event::Invitation);
    // Nothing happens before B decides.
    assert_eq!(b.s.phase(), Phase::Invited);
    let accept = b.s.accept(&b.id).unwrap();
    assert_eq!(b.s.phase(), Phase::Active);
    assert_eq!(a.one(&accept), Event::Started);
    assert_eq!(a.s.phase(), Phase::Active);
    (a, b)
}

#[test]
fn invitation_consent_and_messages_both_ways() {
    let (mut a, mut b) = pair();
    let m = a.send("hello from a");
    assert!(m.starts_with("[Whinchat: encrypted message."));
    assert!(!m.contains("hello"));
    assert_eq!(b.one(&m), text("hello from a"));
    let r = b.send("hello from b");
    assert_eq!(a.one(&r), text("hello from b"));
    // The safety number is the same on both sides and has 12 groups of 5 digits.
    let sa = a.s.safety_number(&a.id).unwrap();
    assert_eq!(Some(sa.clone()), b.s.safety_number(&b.id));
    assert_eq!(sa.split(' ').count(), 12);
    assert!(sa.split(' ').all(|g| g.len() == 5));
}

#[test]
fn decline_and_end() {
    let (mut a, mut b) = (Client::new(), Client::new());
    let invite = a.s.invite(&a.id).unwrap();
    b.one(&invite);
    let no = b.s.decline().unwrap();
    assert_eq!(b.s.phase(), Phase::Idle);
    assert_eq!(a.one(&no), Event::Declined);
    assert_eq!(a.s.phase(), Phase::Idle);

    let (mut a, mut b) = pair();
    let end = a.s.end();
    assert_eq!(a.s.phase(), Phase::Idle);
    assert_eq!(b.one(&end), Event::Ended);
    // An end is not signed: it closes the session but never opens plain text on the other side.
    assert_eq!(b.s.phase(), Phase::Broken(Broken::EndedByPeer));
    assert!(b.s.phase().protects());
    assert!(b.s.encrypt(&b.id, "x").is_err());
    b.s.end();
    assert_eq!(b.s.phase(), Phase::Idle);
}

#[test]
fn an_end_anyone_can_forge_does_not_open_plain_text() {
    let (_a, mut b) = pair();
    // The service makes the end itself: no key is needed for it.
    let forged = wire::encode(wire::Kind::End, b"");
    assert_eq!(b.one(&forged), Event::Ended);
    assert!(b.s.phase().protects());
    // A pending invitation is only withdrawn.
    let (mut c, mut d) = (Client::new(), Client::new());
    d.one(&c.s.invite(&c.id).unwrap());
    assert_eq!(d.one(&forged), Event::Ended);
    assert_eq!(d.s.phase(), Phase::Idle);
}

#[test]
fn a_renewal_with_a_new_identity_key_is_refused() {
    let (mut a, mut b) = pair();
    // A's turn in epoch 1 (leaf 1); the commit carries another key than the pinned one.
    let other = Identity::generate().unwrap();
    let commit = a.s.renewal_with_new_key(&a.id, &other).unwrap();
    assert_eq!(b.one(&commit), Event::OutOfStep);
    assert_eq!(b.s.phase(), Phase::Broken(Broken::OutOfStep));
    assert_eq!(b.s.peer_key(), Some(a.id.public().to_vec()));
    // An honest renewal keeps the key and goes through.
    let (mut a, mut b) = pair();
    let commit = renew(&mut a);
    assert_eq!(b.one(&commit), Event::Renewed);
    assert_eq!(b.s.peer_key(), Some(a.id.public().to_vec()));
}

#[test]
fn an_acceptance_without_an_invitation_is_ignored() {
    let (mut a, mut b, mut c) = (Client::new(), Client::new(), Client::new());
    let invite = a.s.invite(&a.id).unwrap();
    b.one(&invite);
    let accept = b.s.accept(&b.id).unwrap();
    // C never invited: the acceptance means nothing to it.
    assert_eq!(c.one(&accept), Event::Ignored);
    // A third party's welcome for another key package is not for A.
    let mut a2 = Client::new();
    a2.s.invite(&a2.id).unwrap();
    assert_eq!(a2.one(&accept), Event::Unreadable(Unreadable::OtherSession));
    assert_eq!(a2.s.phase(), Phase::Inviting);
}

#[test]
fn lost_messages_do_not_stop_the_session() {
    let (mut a, mut b) = pair();
    let _lost1 = a.send("one");
    let _lost2 = a.send("two");
    let three = a.send("three");
    assert_eq!(b.one(&three), text("three"));
}

#[test]
fn duplicates_are_refused_without_harm() {
    let (mut a, mut b) = pair();
    let m = a.send("once");
    assert_eq!(b.one(&m), text("once"));
    assert_eq!(b.one(&m), Event::Unreadable(Unreadable::Damaged));
    assert_eq!(b.s.phase(), Phase::Active);
    let n = a.send("next");
    assert_eq!(b.one(&n), text("next"));
}

#[test]
fn reordered_messages_decrypt() {
    let (mut a, mut b) = pair();
    let m: Vec<String> = (0..5).map(|i| a.send(&format!("m{i}"))).collect();
    for i in [4, 0, 3, 1, 2] {
        assert_eq!(b.one(&m[i]), text(&format!("m{i}")));
    }
}

#[test]
fn edited_and_damaged_text_is_unreadable_not_fatal() {
    let (mut a, mut b) = pair();
    let m = a.send("original");
    // The service changed one character of the payload.
    let mut chars: Vec<char> = m.chars().collect();
    let at = chars.len() - 5;
    chars[at] = if chars[at] == 'A' { 'B' } else { 'A' };
    let changed: String = chars.into_iter().collect();
    assert_eq!(b.one(&changed), Event::Unreadable(Unreadable::Damaged));
    // An edit made in Whinchat is a new ciphertext.
    let edit = a.send("edited");
    assert_eq!(b.one(&edit), text("edited"));
    // The edited-away original can still be read (it was never delivered).
    assert_eq!(b.one(&m), text("original"));
    assert_eq!(b.s.phase(), Phase::Active);
    // Plain text where a wire message is expected.
    assert_eq!(b.one("hello"), Event::Unreadable(Unreadable::Damaged));
}

#[test]
fn deleted_messages_leave_the_rest_readable() {
    let (mut a, mut b) = pair();
    let _deleted = a.send("deleted by the service");
    let after = a.send("after");
    assert_eq!(b.one(&after), text("after"));
}

/// Renews when it is the side's turn, as the glue does before a send.
fn renew(c: &mut Client) -> String {
    let commit = c.s.begin_renewal(&c.id).unwrap();
    c.s.confirm_renewal().unwrap();
    commit
}

#[test]
fn key_renewal_in_turns() {
    let (mut a, mut b) = pair();
    // Epoch 1: the joiner (A, leaf 1) has the turn.
    assert_eq!(b.s.begin_renewal(&b.id), Err(crate::Error::State));
    for i in 0..RENEW_AFTER {
        assert!(!a.s.renewal_due());
        let m = a.send(&format!("{i}"));
        b.one(&m);
    }
    assert!(a.s.renewal_due());
    let c1 = renew(&mut a);
    assert_eq!(a.s.epoch(), Some(2));
    assert_eq!(b.one(&c1), Event::Renewed);
    assert_eq!(b.s.epoch(), Some(2));
    // Now B has the turn, A does not.
    assert_eq!(a.s.begin_renewal(&a.id), Err(crate::Error::State));
    let c2 = renew(&mut b);
    assert_eq!(a.one(&c2), Event::Renewed);
    let m = a.send("after two renewals");
    assert_eq!(b.one(&m), text("after two renewals"));
}

#[test]
fn a_cancelled_renewal_changes_nothing() {
    let (mut a, mut b) = pair();
    let _unsent = a.s.begin_renewal(&a.id).unwrap();
    a.s.cancel_renewal();
    assert_eq!(a.s.epoch(), Some(1));
    let m = a.send("still epoch 1");
    assert_eq!(b.one(&m), text("still epoch 1"));
}

#[test]
fn messages_around_a_renewal_in_any_order() {
    let (mut a, mut b) = pair();
    let before = a.send("before");
    let commit = renew(&mut a);
    let after = a.send("after");
    // After arrives first: held back, then read when the renewal comes.
    assert_eq!(b.one(&after), Event::Waiting);
    assert_eq!(b.got(&commit), vec![Event::Renewed, text("after")]);
    // A message of the old epoch, after the renewal: still readable.
    assert_eq!(b.one(&before), text("before"));
}

#[test]
fn a_lost_renewal_makes_the_session_out_of_step_and_it_is_rebuilt() {
    let (mut a, mut b) = pair();
    let _lost_commit = renew(&mut a);
    let m1 = a.send("1");
    let m2 = a.send("2");
    let m3 = a.send("3");
    assert_eq!(b.one(&m1), Event::Waiting);
    assert_eq!(b.one(&m2), Event::Waiting);
    assert_eq!(b.one(&m3), Event::OutOfStep);
    assert_eq!(b.s.phase(), Phase::Broken(Broken::OutOfStep));
    assert!(b.s.phase().protects());
    // Nothing can be sent until it is rebuilt.
    assert!(b.s.encrypt(&b.id, "plain?").is_err());
    let invite = b.s.invite(&b.id).unwrap();
    // A's session is active, so the new invitation does not replace it silently.
    assert_eq!(a.one(&invite), Event::Invitation);
    assert_eq!(a.s.phase(), Phase::Broken(Broken::PeerRestarted));
    assert!(a.s.encrypt(&a.id, "x").is_err());
    let accept = a.s.accept(&a.id).unwrap();
    assert_eq!(b.one(&accept), Event::Started);
    let m = b.send("rebuilt");
    assert_eq!(a.one(&m), text("rebuilt"));
    // The same identity keys: the same safety number as before.
    assert_eq!(a.s.safety_number(&a.id), b.s.safety_number(&b.id));
}

#[test]
fn a_message_two_epochs_ahead_is_out_of_step_at_once() {
    let (mut a, mut b) = pair();
    let _c1 = renew(&mut a);
    // B's turn is skipped by the test: B renews on a copy that A reads, B itself never gets c1.
    let c2 = {
        // A applies a renewal of its own out of turn, as a damaged client would.
        let c = a.s.renewal_out_of_turn(&a.id).unwrap();
        a.s.confirm_renewal().unwrap();
        c
    };
    let _ = c2;
    let m = a.send("epoch 3");
    assert_eq!(b.one(&m), Event::OutOfStep);
}

#[test]
fn concurrent_commits_cannot_happen_and_an_out_of_turn_commit_is_refused() {
    let (mut a, mut b) = pair();
    // Both try to renew in the same epoch: only the side whose turn it is can.
    let ca = a.s.begin_renewal(&a.id);
    let cb = b.s.begin_renewal(&b.id);
    assert!(ca.is_ok());
    assert_eq!(cb, Err(crate::Error::State));
    a.s.cancel_renewal();
    // A damaged B commits anyway, at the same time as A.
    let forced = b.s.renewal_out_of_turn(&b.id).unwrap();
    let ca = renew(&mut a);
    assert_eq!(a.one(&forced), Event::OutOfStep);
    assert_eq!(a.s.phase(), Phase::Broken(Broken::OutOfStep));
    // B, which still waits for its own commit, reads A's as the valid one.
    b.s.cancel_renewal();
    assert_eq!(b.one(&ca), Event::Renewed);
}

#[test]
fn concurrent_invitations_pick_the_same_one_on_both_sides() {
    let (mut a, mut b) = (Client::new(), Client::new());
    let ia = a.s.invite(&a.id).unwrap();
    let ib = b.s.invite(&b.id).unwrap();
    let ea = a.one(&ib);
    let eb = b.one(&ia);
    // Exactly one side switches to the other's invitation.
    let (inviter, invitee) = match (ea, eb) {
        (Event::Invitation, Event::Ignored) => (&mut b, &mut a),
        (Event::Ignored, Event::Invitation) => (&mut a, &mut b),
        other => panic!("{other:?}"),
    };
    assert_eq!(invitee.s.phase(), Phase::Invited);
    assert_eq!(inviter.s.phase(), Phase::Inviting);
    // The side that lost pressed "start" too: it holds the chat until the person decides (V2).
    assert!(invitee.s.crossed() && invitee.s.protects());
    assert!(!inviter.s.crossed());
    let saved = invitee.s.save();
    assert!(Session::load(&saved).unwrap().protects());
    let mut restored = Session::load(&saved).unwrap();
    restored.mark_restored();
    assert_eq!(restored.phase(), Phase::Broken(Broken::Restored));
    let mut declined = Session::load(&saved).unwrap();
    declined.decline().unwrap();
    assert_eq!(declined.phase(), Phase::Inviting);
    let mut ended = Session::load(&saved).unwrap();
    ended.receive(&wire::encode(wire::Kind::End, b""), false);
    assert_eq!(ended.phase(), Phase::Broken(Broken::EndedByPeer));
    let accept = invitee.s.accept(&invitee.id).unwrap();
    assert!(!invitee.s.crossed());
    assert_eq!(inviter.one(&accept), Event::Started);
}

#[test]
fn restore_from_a_backup_never_reuses_old_keys() {
    let (mut a, mut b) = pair();
    let m = a.send("first");
    b.one(&m);
    let backup = a.s.save();
    let m = a.send("second");
    b.one(&m);
    // The old copy loads, but the glue marks it restored: all group secrets are dropped.
    let mut old = Session::load(&backup).unwrap();
    assert_eq!(old.phase(), Phase::Active);
    old.mark_restored();
    assert_eq!(old.phase(), Phase::Broken(Broken::Restored));
    assert!(old.encrypt(&a.id, "with old keys").is_err());
    assert!(old.epoch().is_none());
    a.s = old;
    // Rebuild: a new invitation, accepted by B.
    let invite = a.s.invite(&a.id).unwrap();
    assert_eq!(b.one(&invite), Event::Invitation);
    let accept = b.s.accept(&b.id).unwrap();
    assert_eq!(a.one(&accept), Event::Started);
    let m = a.send("third");
    assert_eq!(b.one(&m), text("third"));
}

/// A saved session whose group state does not load (another library version, a lost entry) is
/// a protected chat that cannot go on: broken, never idle, so no text goes out in plain text.
#[test]
fn a_session_whose_group_does_not_load_is_broken_not_idle() {
    let (a, _b) = pair();
    let mut saved: serde_json::Value = serde_json::from_slice(&a.s.save()).unwrap();
    saved["store"] = serde_json::json!([]);
    let s = Session::load(&serde_json::to_vec(&saved).unwrap()).unwrap();
    assert_eq!(s.phase(), Phase::Broken(Broken::Restored));
    assert!(s.epoch().is_none());
    assert!(s.phase().protects());
}

#[test]
fn save_and_load_keep_a_working_session() {
    let (mut a, mut b) = pair();
    let commit = renew(&mut a);
    b.one(&commit);
    let held = a.send("held");
    let mut b2 = Client {
        id: Identity::from_bytes(&b.id.to_bytes()).unwrap(),
        s: Session::load(&b.s.save()).unwrap(),
    };
    assert_eq!(b2.one(&held), text("held"));
    let r = b2.send("reply");
    assert_eq!(a.one(&r), text("reply"));
    // A saved invitation survives too.
    let mut c = Client::new();
    let inv = c.s.invite(&c.id).unwrap();
    let mut d = Client::new();
    d.one(&inv);
    let mut d2 = Client {
        id: Identity::from_bytes(&d.id.to_bytes()).unwrap(),
        s: Session::load(&d.s.save()).unwrap(),
    };
    let mut c2 = Client {
        id: Identity::from_bytes(&c.id.to_bytes()).unwrap(),
        s: Session::load(&c.s.save()).unwrap(),
    };
    let acc = d2.s.accept(&d2.id).unwrap();
    assert_eq!(c2.one(&acc), Event::Started);
}

#[test]
fn own_echoes_and_hostile_input() {
    let (mut a, mut b) = pair();
    let m = a.send("mine");
    assert_eq!(a.s.receive(&m, true)[0].1, Event::Ignored);
    // Even when the service hides that it is ours, it is not shown as the other side's.
    assert_eq!(a.one(&m), Event::Unreadable(Unreadable::OtherDevice));
    for bad in [
        wire::encode(wire::Kind::Msg, b"\x00"),
        wire::encode(wire::Kind::Msg, &[0xff; 300]),
        wire::encode(wire::Kind::Invite, b"\x00\x01\x00\x05"),
        wire::encode(wire::Kind::Accept, &[0x00, 0x01, 0x00, 0x03, 0x00]),
        // An invitation where a message is expected and the other way round.
        wire::encode(
            wire::Kind::Msg,
            &wire::parse(&Client::new().s.invite(&Client::new().id).unwrap())
                .unwrap()
                .payload,
        ),
        wire::encode(wire::Kind::Invite, &wire::parse(&m).unwrap().payload),
        wire::encode(wire::Kind::Accept, &wire::parse(&m).unwrap().payload),
    ] {
        let e = b.one(&bad);
        assert!(matches!(e, Event::Unreadable(_) | Event::Ignored), "{e:?}");
        assert_eq!(b.s.phase(), Phase::Active);
    }
    assert!(Session::load(b"{}").is_none());
    assert!(Session::load(&[0xff; 64]).is_none());
    assert!(Identity::from_bytes(b"[]").is_none());
    let long = "x".repeat(crate::MAX_PLAINTEXT + 1);
    assert_eq!(a.s.encrypt(&a.id, &long), Err(crate::Error::TooLarge));
}
