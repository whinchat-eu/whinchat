//! The contact book: merge, unmerge, the limits and hostile stored data.

use super::book::*;
use super::*;

fn seed(account: &str, person: &str, name: &str) -> Seed {
    Seed {
        key: IdKey::new(account, person),
        name: name.into(),
        detail: None,
        convs: vec![(format!("c-{person}"), name.into())],
    }
}

fn three() -> Vec<Seed> {
    vec![
        seed("corp:a", "dm:1", "Ada Lovelace"),
        seed("talk:b", "dm:2", "Ada L."),
        seed("matrix:m", "@ada:example.invalid", "ada"),
    ]
}

#[test]
fn every_identity_is_listed_alone_until_the_person_merges() {
    let book = Book::default();
    let entries = book.directory(&three());
    assert_eq!(entries.len(), 3);
    assert!(entries.iter().all(|e| !e.saved && e.idents.len() == 1));
    assert_eq!(entries[0].name, "ada", "sorted without case");
    assert!(book.is_empty());
}

#[test]
fn a_merge_is_by_choice_and_an_unmerge_gives_back_what_each_had() {
    let seeds = three();
    let mut book = Book::default();
    let (a, b, c) = (
        IdKey::new("corp:a", "dm:1").entry_id(),
        IdKey::new("talk:b", "dm:2").entry_id(),
        IdKey::new("matrix:m", "@ada:example.invalid").entry_id(),
    );
    assert!(book.set_notes(&a, "met at the fair", &seeds));
    assert!(book.set_notes(&b, "prefers the phone", &seeds));
    let merged = book.merge(&a, &b, &seeds).unwrap();
    let m = book.contact(&merged).unwrap();
    assert_eq!((m.name.as_str(), m.parts.len()), ("Ada Lovelace", 2));
    assert_eq!(m.notes, "met at the fair\n\nprefers the phone");
    // A third one joins by id of the contact.
    let id = book.merge(&merged, &c, &seeds).unwrap();
    assert_eq!(id, merged);
    assert_eq!(book.contact(&id).unwrap().parts.len(), 3);
    assert_eq!(book.directory(&seeds).len(), 1);
    // The second part leaves with its own name and notes.
    let split = book.unmerge(&id, 1).unwrap();
    let s = book.contact(&split).unwrap();
    assert_eq!(
        (s.name.as_str(), s.notes.as_str()),
        ("Ada L.", "prefers the phone")
    );
    let rest = book.contact(&id).unwrap();
    assert_eq!(rest.parts.len(), 2);
    assert_eq!(
        rest.notes, "met at the fair",
        "the notes of the part that left went with it"
    );
    assert_eq!(book.directory(&seeds).len(), 2);
    // Back to nothing but the first contact's own data.
    assert!(book.split_all(&id));
    let names: Vec<String> = book
        .directory(&seeds)
        .iter()
        .map(|e| e.name.clone())
        .collect();
    assert_eq!(names, ["ada", "Ada L.", "Ada Lovelace"]);
    let a_again = book
        .directory(&seeds)
        .into_iter()
        .find(|e| e.name == "Ada Lovelace")
        .unwrap();
    assert_eq!(a_again.notes, "met at the fair");
}

#[test]
fn unknown_equal_and_impossible_merges_change_nothing() {
    let seeds = three();
    let mut book = Book::default();
    let a = IdKey::new("corp:a", "dm:1").entry_id();
    assert!(book.merge(&a, &a, &seeds).is_none());
    assert!(book.merge(&a, "i:nobody|x", &seeds).is_none());
    assert!(book.merge(&a, "c-99", &seeds).is_none());
    assert!(
        book.contacts.is_empty() && !book.dirty,
        "nothing was created on the way"
    );
    assert!(book.unmerge("c-1", 0).is_none());
    assert!(!book.rename("c-1", "x", &seeds));
    assert!(!book.split_all("c-1"));
}

#[test]
fn renaming_notes_and_avatar_make_a_contact_of_a_lone_identity() {
    let seeds = three();
    let mut book = Book::default();
    let a = IdKey::new("corp:a", "dm:1").entry_id();
    assert!(book.set_avatar(&a, "teal", &seeds));
    assert!(!book.set_avatar(&a, "teal", &seeds));
    assert!(
        !book.set_avatar(&a, "<script>", &seeds),
        "only the listed colours"
    );
    let id = book.contacts[0].id.clone();
    assert!(book.rename(&id, "  Countess \u{7} Ada  ", &seeds));
    assert_eq!(book.contacts[0].name, "Countess  Ada");
    assert!(!book.rename(&id, "   ", &seeds));
    assert!(book.set_notes(&id, &"x".repeat(10_000), &seeds));
    assert_eq!(book.contacts[0].notes.chars().count(), MAX_NOTES_CHARS);
    // A lone contact the person never changed goes back to being listed alone.
    let b = IdKey::new("talk:b", "dm:2").entry_id();
    let m = book.merge(&id, &b, &seeds).unwrap();
    assert!(book.split_all(&m));
    assert_eq!(
        book.contacts.len(),
        2,
        "both had something of their own or were merged"
    );
}

#[test]
fn a_dismissal_survives_the_merge_ids_changing_and_ends_with_a_merge() {
    let seeds = three();
    let mut book = Book::default();
    let entries = book.directory(&seeds);
    assert!(book.dismiss(&entries[0], &entries[1]));
    let (a, b) = (entries[0].id.clone(), entries[1].id.clone());
    let merged = book.merge(&a, &b, &seeds).unwrap();
    assert_eq!(
        book.dismissed_count(),
        0,
        "merged by choice: no longer 'not the same'"
    );
    book.split_all(&merged);
    assert!(!book.is_dismissed(&entries[0], &entries[1]));
}

#[test]
fn the_contact_of_a_writer_is_found_by_any_of_their_keys() {
    let seeds = three();
    let mut book = Book::default();
    let (a, b) = (
        IdKey::new("corp:a", "dm:1").entry_id(),
        IdKey::new("talk:b", "dm:2").entry_id(),
    );
    book.merge(&a, &b, &seeds).unwrap();
    let keys = person_keys(Some("someone"), "Ada L.", Some("2"));
    assert!(
        book.contact_of("talk:b", &keys).is_some(),
        "the direct chat finds the contact"
    );
    assert!(
        book.contact_of("talk:b", &person_keys(None, "x", Some("3")))
            .is_none()
    );
    let keys = person_keys(None, "ada", Some("2"));
    assert_eq!(keys, ["name:ada", "dm:2"]);
    assert!(book.contact_of("talk:b", &keys).is_some());
    assert!(
        book.contact_of("corp:a", &keys).is_none(),
        "another account"
    );
}

#[test]
fn an_account_that_goes_takes_its_identities_along() {
    let seeds = three();
    let mut book = Book::default();
    let entries = book.directory(&seeds);
    book.dismiss(&entries[0], &entries[1]);
    book.merge(&entries[0].id, &entries[2].id, &seeds).unwrap();
    assert!(book.forget_account("matrix:m"));
    assert_eq!(book.contacts[0].parts.len(), 1);
    assert!(book.forget_account("corp:a"));
    assert!(book.contacts.is_empty());
    assert!(!book.forget_account("corp:a"));
}

#[test]
fn the_stored_form_round_trips_and_hostile_data_is_cleaned() {
    let seeds = three();
    let mut book = Book::default();
    let entries = book.directory(&seeds);
    book.dismiss(&entries[1], &entries[2]);
    book.merge(&entries[0].id, &entries[1].id, &seeds).unwrap();
    book.dirty = false;
    let again = Book::from_slice(&book.to_vec()).unwrap();
    assert_eq!(again, book);
    for bad in [
        &b""[..],
        b"null",
        b"[]",
        br#"{"v":2,"contacts":[]}"#,
        b"\xff\xfe",
        br#"{"v":1,"contacts":[1,"x",{"id":"a","parts":[{"account":"","person":"p"}]},{"id":"","parts":[{"account":"a","person":"p"}]}],"dismissed":[1,[1,2,3,4],["a","p"]]}"#,
    ] {
        match Book::from_slice(bad) {
            None => {}
            Some(b) => assert!(b.contacts.is_empty() && b.dismissed_count() == 0),
        }
    }
    // An identity in two contacts stays in the first; double ids and bad colours are cleaned.
    let text = br#"{"v":1,"contacts":[
        {"id":"x","name":"One","avatar":"blue","parts":[{"account":"a","person":"p","name":"One"}]},
        {"id":"x","name":"Dup","parts":[{"account":"a","person":"q"}]},
        {"id":"y","name":"","avatar":"evil","parts":[{"account":"a","person":"p","name":"Two"},{"account":"b","person":"p","name":"Bee"}]}]}"#;
    let b = Book::from_slice(text).unwrap();
    assert_eq!(b.contacts.len(), 2);
    assert_eq!(
        b.contacts[1].parts.len(),
        1,
        "a/p is in the first contact only"
    );
    assert_eq!(
        (b.contacts[1].name.as_str(), b.contacts[1].avatar.as_str()),
        ("Bee", "")
    );
}

#[test]
fn the_limits_hold() {
    let many: Vec<String> = (0..MAX_CONTACTS + 50)
        .map(|i| {
            format!(r#"{{"id":"c{i}","parts":[{{"account":"a","person":"p{i}","name":"n"}}]}}"#)
        })
        .collect();
    let text = format!(r#"{{"v":1,"contacts":[{}]}}"#, many.join(","));
    assert_eq!(
        Book::from_slice(text.as_bytes()).unwrap().contacts.len(),
        MAX_CONTACTS
    );
    let pairs: Vec<String> = (0..MAX_DISMISSED + 50)
        .map(|i| format!(r#"["a","p{i}","b","q"]"#))
        .collect();
    let text = format!(r#"{{"v":1,"dismissed":[{}]}}"#, pairs.join(","));
    assert_eq!(
        Book::from_slice(text.as_bytes()).unwrap().dismissed_count(),
        MAX_DISMISSED
    );
}

#[test]
fn the_view_and_the_search_show_the_unified_list() {
    let seeds = three();
    let mut book = Book::default();
    let entries = book.directory(&seeds);
    book.merge(&entries[0].id, &entries[1].id, &seeds).unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&view_json(&book, &seeds, &Briefs::new(), "stored")).unwrap();
    assert_eq!(v["status"], "stored");
    assert_eq!(v["entries"].as_array().unwrap().len(), 2);
    let merged = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["merged"] == true)
        .unwrap();
    assert_eq!(merged["idents"].as_array().unwrap().len(), 2);
    assert!(merged["idents"][0]["convs"][0]["id"].as_str().is_some());
    let all = book.directory(&seeds);
    // The contact of the book comes first, and the name of any identity finds it.
    assert_eq!(find(&all, "lovelace").len(), 1);
    assert!(find(&all, "ada")[0].saved);
    assert!(find(&all, "  ").is_empty() && find(&all, "zzz").is_empty());
    assert_eq!(find(&all, "ADA L.").len(), 1);
}

#[test]
fn an_identity_is_kept_only_under_a_key_the_stored_form_gives_back() {
    let long = format!("dm:{}", "x".repeat(300));
    let mut seeds = vec![
        seed("matrix:m", &long, "Long"),
        seed("talk:b", "dm:2", "Ada"),
    ];
    seeds[1].detail = Some(" +49 \u{7}123 ".into());
    let mut book = Book::default();
    book.set_notes(&IdKey::new("matrix:m", &long).entry_id(), "notes", &seeds);
    assert!(book.set_notes(&IdKey::new("talk:b", "dm:2").entry_id(), "notes", &seeds));
    let back = Book::from_slice(&book.to_vec()).unwrap();
    let (now, later) = (book.directory(&seeds), back.directory(&seeds));
    assert_eq!(now.len(), later.len(), "no ghost identity after a restart");
    for (a, b) in now.iter().zip(&later) {
        assert_eq!((a.saved, &a.name), (b.saved, &b.name));
    }
    let c = back.contact_of("talk:b", &["dm:2".into()]).unwrap();
    assert_eq!(
        c.parts[0].detail,
        book.contact(&c.id).unwrap().parts[0].detail
    );
}
