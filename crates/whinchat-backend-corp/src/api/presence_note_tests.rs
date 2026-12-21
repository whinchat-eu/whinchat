// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! A status note from editor HTML or plain text.

use super::*;

#[test]
fn a_plain_note_is_escaped_into_a_paragraph() {
    assert_eq!(
        note_html_any("Back at 3 & <then> lunch"),
        "<p>Back at 3 &amp; &lt;then&gt; lunch</p>"
    );
    assert_eq!(note_html_any(""), "<p></p>");
    // Editor HTML goes the editor's way.
    assert_eq!(note_html_any("  <p>Out</p>"), note_html("  <p>Out</p>"));
}

/// A mention whose name the editor styled (a span inside the mention's
/// span) is still one mention, named whole.
#[test]
fn a_styled_mention_is_still_one_mention() {
    let editor = r#"<p>ask <a href="mention:8:orgid:b"><span style=" background-color:#fdd472;">Ann</span></a>&nbsp;<a href="mention:8:orgid:b"><span style=" background-color:#fdd472;">Lee</span></a> today</p>"#;
    let html = note_html(editor);
    assert_eq!(
        html.matches("http://schema.skype.com/Mention").count(),
        1,
        "{html}"
    );
    assert!(html.contains("data-itemprops="), "{html}");
    assert!(
        html.contains("Ann Lee</span>") || html.contains(">Ann Lee<"),
        "{html}"
    );
    assert!(html.ends_with("today</p>"), "{html}");
    assert!(html.contains(">Ann Lee</span>"), "{html}");
}
