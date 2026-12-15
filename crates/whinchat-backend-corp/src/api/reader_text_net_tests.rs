// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! More of Immersive Reader's card text: connector cards in full, sign-in
//! cards and what has no text.

use super::*;
use serde_json::json;

#[test]
fn connector_cards_read_every_section_field() {
    let c = json!({"title": "Build", "text": "Nightly",
    "sections": [
        {"title": "Tests", "text": "All passed", "activityTitle": "CI",
         "activitySubtitle": "today", "activityText": "Green."},
        {}
    ]});
    assert_eq!(
        card_text(O365, &c),
        "Card title:\nBuild. \n\nCard text content:\nNightly. \n\n\
         Section 1:\n\nSection title:\nTests. \n\nSection text:\nAll passed. \n\n\
         Activity title:\nCI. \n\nActivity subtitle:\ntoday. \n\nActivity text:\nGreen. \n\n\
         Section 2:\n\n"
    );
}

#[test]
fn sign_in_cards_read_like_hero_cards_and_others_have_no_text() {
    let c = json!({"text": "<i>Please</i> sign in", "buttons": [{"type": "signin", "title": ""}]});
    assert_eq!(
        card_text("Application/Vnd.Microsoft.Card.Signin", &c),
        "Card text content:\nPlease sign in. \n\nButton 1:\n\nButton title:\n\n"
    );
    assert_eq!(card_text(HERO, &json!("not an object")), "");
    assert_eq!(card_text("application/vnd.microsoft.card.list", &c), "");
    // An empty message stays empty; a card with no placeholder leaves the
    // HTML as it is.
    assert_eq!(
        reader_html("", "RichText/Html", &[(HERO.into(), json!({"title": "x"}))]),
        ""
    );
    assert_eq!(
        reader_html(
            "<p>plain</p>",
            "RichText/Html",
            &[(HERO.into(), json!({"title": "x"}))]
        ),
        "<p>plain</p>"
    );
    // Each card takes the next placeholder; `$` in the text is literal.
    let raw = "<span itemid=\"1\"><span>a</span></span>|<span itemid=\"2\"><span>b</span></span>";
    let got = reader_html(
        raw,
        "RichText/Html",
        &[
            (ADAPTIVE.into(), json!({"speak": "one $1"})),
            (ADAPTIVE.into(), json!({"speak": "two"})),
        ],
    );
    assert_eq!(got, "<br> one $1 <br>|<br> two <br>");
}
