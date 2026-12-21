// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! An app's description with blank lines between blocks, a backslash
//! before something that isn't punctuation, links missing their closing
//! parenthesis, and marks with nothing between them.

use super::*;

#[test]
fn blank_lines_end_paragraphs_and_lists() {
    let d = "First.\n\n- a\n\nSecond.";
    assert_eq!(
        description_html(d),
        "<p>First.</p><ul><li>a</li></ul><p>Second.</p>"
    );
}

#[test]
fn a_link_text_ends_at_its_own_bracket() {
    // "[New]" is no link; the link after it keeps its own text.
    assert_eq!(
        description_html("[New] Plans. [Learn more](https://x.example/)"),
        "<p>[New] Plans. <a href=\"https://x.example/\">Learn more</a></p>"
    );
    // Brackets inside a link text nest.
    assert_eq!(
        description_html("[a [b] c](https://x.example/)"),
        "<p><a href=\"https://x.example/\">a [b] c</a></p>"
    );
}

#[test]
fn half_written_markup_is_shown_as_typed() {
    // A backslash before a letter stays; a link without its ")" or "](";
    // empty emphasis marks.
    assert_eq!(description_html(r"C:\path"), r"<p>C:\path</p>");
    assert_eq!(
        description_html("[docs](https://x.example"),
        "<p>[docs](https://x.example</p>"
    );
    assert_eq!(description_html("[docs] here"), "<p>[docs] here</p>");
    assert_eq!(description_html("****"), "<p>****</p>");
    // An escaped quote is escaped for the page.
    assert_eq!(
        description_html("say \\\"hi\\\""),
        "<p>say &quot;hi&quot;</p>"
    );
}
