// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Your message in the edit box, for what the other tests don't put in
//! it: a Loop link Teams unfurled, a sticker, a picture whose id can't be
//! used, a marker with no picture, a custom emoji and a shared contact's
//! icon.

use super::*;

#[test]
fn the_edit_box_keeps_links_stickers_emoji_and_contact_icons() {
    let sticker = "https://teams.public.onecdn.static.microsoft/evergreen-assets/stickers/cat.png";
    let pics = vec![
        r#"a href="https://loop.cloud.microsoft/p/abc" itemtype="http://schema.skype.com/FluidAutoEmbedLink""#
            .to_string(),
        format!(r#"img src="{sticker}" itemtype="http://schema.skype.com/Sticker" alt="Cat""#),
        r#"img src="https://us-api.asm.skype.com/v1/objects/0-x/views/imgo" itemtype="http://schema.skype.com/AMSImage" itemid="bad id!""#
            .to_string(),
    ];
    let marked = format!(
        r#"<p>see <img src="{PIC_SRC}0"> and <img src="{PIC_SRC}1"><img src="{PIC_SRC}2"><img src="{PIC_SRC}9"><img src="{CUSTOM_EMOJI_SRC}doc-1" alt="party"><img src="{CONTACT_CARD_SRC}"></p>"#
    );
    let (html, media) = edit_form(&marked, &pics, &[]);
    // The Loop link goes back as its address.
    assert!(
        html.contains(
            r#"<a href="https://loop.cloud.microsoft/p/abc">https://loop.cloud.microsoft/p/abc</a>"#
        ),
        "{html}"
    );
    // The sticker at Teams' size.
    assert!(
        html.contains(&format!(
            r#"<img src="{sticker}" width="180" height="180">"#
        )),
        "{html}"
    );
    // A picture whose id isn't one, and a marker with no picture: dropped.
    assert!(
        !html.contains("imgo") && !html.contains("ost-pic:"),
        "{html}"
    );
    // The custom emoji and the contact's icon stay as they are.
    assert!(html.contains(&format!(
        r#"<img src="{CUSTOM_EMOJI_SRC}doc-1" alt="party">"#
    )));
    assert!(html.contains(&format!(r#"<img src="{CONTACT_CARD_SRC}">"#)));
    let kinds: Vec<(&str, &str, &str)> = media
        .iter()
        .map(|m| (m.kind.as_str(), m.id.as_str(), m.title.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [("sticker", "", "Cat"), ("custom", "party;doc-1", "party")]
    );
}

#[test]
fn mentions_in_the_edit_box_keep_their_kind() {
    let span = |t: &str| format!(r#"<span class="mention" itemtype="x">{t}</span>"#);
    let mentions = |list: &[(&str, &str)]| {
        list.iter()
            .map(|(m, k)| (m.to_string(), k.to_string()))
            .collect::<Vec<_>>()
    };
    // A person whose name carries markup: one link, still a pick.
    let html = format!("<p>{}</p>", span("<b>Ann</b> Lee"));
    assert_eq!(
        mentions_as_tokens(&html, &mentions(&[("8:orgid:a", "person")])),
        r#"<p><a href="mention:8:orgid:a#e0"><b>Ann</b> Lee</a></p>"#
    );
    // Everyone and a shared contact: one link each, by their own scheme.
    let html = format!("<p>{} {}</p>", span("Everyone"), span("Bob Smith"));
    assert_eq!(
        mentions_as_tokens(
            &html,
            &mentions(&[
                ("19:x@thread.v2", "everyone"),
                ("8:orgid:b", "share-contact")
            ])
        ),
        r#"<p><a href="mention-everyone:19:x@thread.v2">Everyone</a> <a href="mention-contact:8:orgid:b">Bob Smith</a></p>"#
    );
    // A mention with no entry left: just its text.
    let html = format!("<p>{}</p>", span("Cy"));
    assert_eq!(mentions_as_tokens(&html, &[]), "<p>Cy</p>");
}

#[test]
fn a_quotes_preview_reads_lists_as_teams_does() {
    assert_eq!(
        quote_preview(
            "<p>Plan:</p><ol><li>one</li><li>two</li></ol><ul><li>milk</li></ul><li>loose</li>after"
        ),
        "Plan: 1. one 2. two \u{2022} milk loose after"
    );
}

#[test]
fn a_legacy_transcript_shows_only_in_a_one_to_one_chat() {
    let transcript = |conv: &str| {
        serde_json::json!({"id": "1", "messagetype": "RichText/Media_CallTranscript",
            "conversationid": conv, "content": "<URIObject/>",
            "from": "https://amer.ng.msg.teams.microsoft.com/v1/users/ME/contacts/8:orgid:a",
            "originalarrivaltime": "2026-12-01T10:00:00.000Z"})
    };
    let v = message_view(&transcript("19:a_b@unq.gbl.spaces"), "8:orgid:me", "Me").unwrap();
    assert_eq!(v.kind, "event");
    assert_eq!(
        v.event.as_ref().map(|e| e.kind.as_str()),
        Some("Transcript")
    );
    assert!(message_view(&transcript("19:group@thread.v2"), "8:orgid:me", "Me").is_none());
}

#[test]
fn a_lone_angle_bracket_is_text_and_nothing_repeats() {
    // A `<` that opens no tag stays text; one cut off at the end drops.
    // Either way what came before it shows once.
    assert_eq!(quote_preview("a < b"), "a < b");
    assert_eq!(quote_preview("text <b unterminated"), "text");
    // The compose box's HTML going out keeps it once too.
    let (html, _) = teams_html_with_media("<p>a</p>b <c", &[]);
    assert_eq!(html.matches("b ").count(), 1, "{html}");
}

#[test]
fn the_edit_box_keeps_spaces_between_formatted_words() {
    // Two words formatted apart, two mentions: the space between them
    // stays; only white space between block tags goes.
    let (html, _) = edit_form("<p><b>bold</b> <i>italic</i></p>\r\n<p>next</p>", &[], &[]);
    assert_eq!(html, "<p><b>bold</b> <i>italic</i></p><p>next</p>");
    let both = r#"<p><span class="mention">Ann</span> <span class="mention">Bob</span></p>"#;
    let (html, _) = edit_form(
        both,
        &[],
        &[
            ("8:orgid:a".into(), "everyone".into()),
            ("8:orgid:b".into(), "share-contact".into()),
        ],
    );
    assert_eq!(
        html,
        r#"<p><a href="mention-everyone:8:orgid:a">Ann</a> <a href="mention-contact:8:orgid:b">Bob</a></p>"#
    );
}
