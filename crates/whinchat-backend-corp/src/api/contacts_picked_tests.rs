// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Add contact's body for the less usual picks: a person known only by
//! one of their addresses, or by neither, someone who isn't a person, and
//! a typed contact's checks; and which contacts take their profile's name.

use super::*;

fn person(mail: &str, upn: &str) -> PickedContact {
    PickedContact {
        person: Candidate {
            mri: "8:orgid:1f2e".into(),
            name: "Ann Lee".into(),
            given: "Ann".into(),
            surname: "Lee".into(),
            mail: mail.into(),
            upn: upn.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn a_person_known_by_one_address_uses_it_for_both() {
    // No mail: the sign-in name is the address.
    let b = picked_body(&person("", "ann@contoso.test")).unwrap();
    assert_eq!(b["defaultEmail"], "ann@contoso.test");
    assert_eq!(b["emails"][0]["address"], "ann@contoso.test");
    assert_eq!(b["webAccounts"][0]["userId"], "ann@contoso.test");
    // No sign-in name: the mail is the account.
    let b = picked_body(&person("ann.lee@contoso.test", "")).unwrap();
    assert_eq!(b["webAccounts"][0]["userId"], "ann.lee@contoso.test");
    // Without an object id and tenant, only the profile account.
    assert_eq!(b["webAccounts"].as_array().unwrap().len(), 1);
}

#[test]
fn a_person_with_no_address_has_no_email() {
    let b = picked_body(&person("", "")).unwrap();
    assert_eq!(b["emails"], serde_json::json!([]));
    assert_eq!(b["defaultEmail"], "");
    assert_eq!(b["names"][0]["displayName"], "Ann Lee");
}

#[test]
fn only_a_person_can_be_picked() {
    let mut p = person("a@b.test", "");
    p.person.mri = "28:bot-id".into();
    assert_eq!(picked_body(&p).unwrap_err().to_string(), "Not a person");
}

#[test]
fn a_typed_contact_needs_a_first_name_and_a_plausible_address() {
    let typed = |first: &str, email: &str| PickedContact {
        first: first.into(),
        last: "Lee".into(),
        email: email.into(),
        ..Default::default()
    };
    assert_eq!(
        picked_body(&typed("  ", "")).unwrap_err().to_string(),
        "A contact needs a first name"
    );
    for bad in ["ann at contoso", "ann @contoso.test"] {
        assert_eq!(
            picked_body(&typed("Ann", bad)).unwrap_err().to_string(),
            "That email address doesn't look right",
            "{bad}"
        );
    }
    let b = picked_body(&typed("Ann", "")).unwrap();
    assert_eq!(b["emails"], serde_json::json!([]));
    assert_eq!(b["names"][0]["displayName"], "Ann Lee");
}

#[test]
fn only_unnamed_directory_contacts_take_their_profiles_name() {
    let contact = |mri: &str, name: &str, first: &str, last: &str| Contact {
        mri: mri.into(),
        name: name.into(),
        first: first.into(),
        last: last.into(),
        email: "ann@contoso.test".into(),
        ..Default::default()
    };
    // Named by their address, or "(No name)": they take it.
    assert!(needs_profile_name(&contact(
        "8:orgid:1",
        "ann@contoso.test",
        "",
        ""
    )));
    assert!(needs_profile_name(&contact(
        "8:orgid:1",
        "(No name)",
        "",
        ""
    )));
    // Not from the directory, with a name part, or a name of their own.
    assert!(!needs_profile_name(&contact(
        "",
        "ann@contoso.test",
        "",
        ""
    )));
    assert!(!needs_profile_name(&contact(
        "8:orgid:1",
        "ann@contoso.test",
        "Ann",
        ""
    )));
    assert!(!needs_profile_name(&contact(
        "8:orgid:1",
        "ann@contoso.test",
        "",
        "Lee"
    )));
    assert!(!needs_profile_name(&contact("8:orgid:1", "Annie", "", "")));
    // A profile without a display name leaves the contact as it was.
    let mut list = [contact("8:orgid:1", "(No name)", "", "")];
    apply_profile_names(
        &mut list,
        &[serde_json::json!({"mri": "8:orgid:1", "displayName": ""})],
    );
    assert_eq!(list[0].name, "(No name)");
    apply_profile_names(
        &mut list,
        &[
            serde_json::json!({"mri": "8:ORGID:1", "displayName": "Ann Lee", "givenName": "Ann", "surname": "Lee"}),
        ],
    );
    assert_eq!(
        (
            list[0].name.as_str(),
            list[0].first.as_str(),
            list[0].last.as_str()
        ),
        ("Ann Lee", "Ann", "Lee")
    );
}
