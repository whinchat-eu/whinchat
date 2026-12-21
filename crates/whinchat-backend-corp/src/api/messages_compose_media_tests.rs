// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! What the fun picker and the compose box send as Teams sends it (pasted
//! pictures, custom emoji, stickers), and the meeting chat settings'
//! sentences the other tests don't reach.

use super::*;

fn media(kind: &str) -> ComposeMedia {
    ComposeMedia {
        kind: kind.into(),
        id: "0-wus-d1-abc".into(),
        title: "Cat & \"dog\"".into(),
        url: "https://us-api.asm.skype.com/v1/objects/0-wus-d1-abc/views/imgo".into(),
        width: 640,
        height: 480,
        file_size: 12_345,
        ..Default::default()
    }
}

#[test]
fn a_pasted_picture_goes_in_its_own_paragraph_at_its_size() {
    let html = compose_media_html(&media("pasted"));
    assert!(html.starts_with("</p><p><img "), "{html}");
    assert!(html.ends_with("></p><p>"), "{html}");
    for part in [
        "src=\"https://us-api.asm.skype.com/v1/objects/0-wus-d1-abc/views/imgo\"",
        "data-inline-image=\"true\"",
        "data-file-size=\"12345\"",
        "width=\"640\" height=\"480\"",
        "id=\"0-wus-d1-abc\" itemid=\"0-wus-d1-abc\"",
        "itemtype=\"http://schema.skype.com/AMSImage\"",
    ] {
        assert!(html.contains(part), "{part} in {html}");
    }
}

#[test]
fn a_custom_emoji_sits_in_the_line_by_its_name() {
    let mut m = media("custom");
    m.id = "party;doc-1".into();
    let html = compose_media_html(&m);
    assert!(html.starts_with("<span contenteditable=\"false\"><img "));
    assert!(html.contains("alt=\"Cat & &quot;dog&quot;\""), "{html}");
    assert!(html.contains("itemid=\"party;doc-1\""));
    assert!(html.contains("itemtype=\"http://schema.skype.com/CustomEmoji\""));
    assert!(html.contains("style=\"width:20px;height:20px;\""));
}

#[test]
fn a_sticker_is_its_own_block_at_teams_size() {
    let html = compose_media_html(&media("sticker"));
    assert!(html.starts_with("</p><p>&nbsp;</p>\n<img "), "{html}");
    assert!(html.contains("height=\"180\""));
    assert!(html.contains("width=\"180\""));
    assert!(html.contains("itemtype=\"http://schema.skype.com/Sticker\""));
    assert!(html.contains("alt=\"Cat & &quot;dog&quot;\""));
}

#[test]
fn something_the_picker_doesnt_make_sends_nothing() {
    assert_eq!(compose_media_html(&media("video")), "");
    assert_eq!(compose_media_html(&ComposeMedia::default()), "");
}

#[test]
fn the_organizations_meeting_chat_settings_have_their_sentences() {
    for (value, text) in [
        (
            "InMeetingRestrictOrganizer",
            "Chat is on during the meeting only, as the organization's policy requires.",
        ),
        (
            "ChatEnabledAnonymousDisabled",
            "External participants may not be able to use the meeting chat, because of the organization's policy.",
        ),
        (
            "InMeetingAnonymousDisabledRestrictOrganizer",
            "External participants may not be able to use the meeting chat, and chat is on during the meeting only, because of the organization's policy.",
        ),
    ] {
        assert_eq!(meeting_policy_text(value), text, "{value}");
    }
}
