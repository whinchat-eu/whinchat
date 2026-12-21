// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Each formatting attribute's allowed values, one by one.

use super::*;

fn keeps(name: &str, v: &str) -> bool {
    attr_value(name, v).as_deref() == Some(v)
}

#[test]
fn layout_attributes_keep_only_their_words_and_sizes() {
    for (name, ok, bad) in [
        ("dir", "RTL", "sideways"),
        ("lang", "de-DE", "de_DE<"),
        ("align", "Center", "inherit"),
        ("valign", "baseline", "center"),
        ("width", "50%", "-5"),
        ("height", "120px", "99999"),
        ("border", "1", "101"),
        ("cellpadding", "4", "x"),
        ("cellspacing", "0", ""),
        ("colspan", "3", "1.5"),
        ("rowspan", "2", "50%"),
        ("span", "10", "1001"),
        ("start", "12", "-1"),
        ("value", "3", "1234567890"),
        ("type", "disc", "decimal"),
        ("nowrap", "", "never dropped"),
    ] {
        assert!(keeps(name, ok), "{name}={ok} kept");
        if name != "nowrap" {
            assert_eq!(attr_value(name, bad), None, "{name}={bad} dropped");
        }
    }
    assert!(keeps("nowrap", "anything"));
}

#[test]
fn colours_fonts_and_names() {
    for v in [
        "#fff",
        "#A1B2C3D4",
        "red",
        "rgb(1, 2, 3)",
        "RGBA(1,2,3,0.5)",
    ] {
        assert!(keeps("color", v), "{v}");
        assert!(keeps("bgcolor", v), "{v}");
    }
    for v in ["#ggg", "#123456789", "rgb(1;2)", "red;x", "url(x)"] {
        assert_eq!(attr_value("color", v), None, "{v}");
    }
    assert!(keeps("face", "Segoe UI, 'Helvetica Neue', sans-serif"));
    assert_eq!(attr_value("face", "x<y"), None);
    assert!(keeps("size", "+2"));
    assert_eq!(attr_value("size", "100"), None);
    assert!(keeps("class", "ql-code-block my_class"));
    assert_eq!(attr_value("class", "a\"b"), None);
    assert!(keeps("id", "x:1.a-b"));
    assert_eq!(attr_value("name", "a b"), None);
    assert!(keeps("title", "Any text, \"quoted\" <even>"));
    assert_eq!(attr_value("alt", &"x".repeat(2001)), None);
}

#[test]
fn teams_and_outlook_markers() {
    assert!(keeps("itemtype", "http://schema.skype.com/CodeBlockEditor"));
    assert_eq!(attr_value("itemtype", "https://evil.example/x"), None);
    assert_eq!(
        attr_value("itemtype", "http://schema.skype.com/a?b=c"),
        None
    );
    assert!(keeps("itemid", "0:abc_def-1.2"));
    assert_eq!(attr_value("itemid", "a/b"), None);
    assert!(keeps("target", "_blank"));
    assert_eq!(attr_value("target", "_blank;x"), None);
    assert!(keeps("rel", "noopener noreferrer"));
    assert_eq!(attr_value("rel", "no-opener"), None);
    assert!(keeps("data-loop-id", "anything at all"));
    assert_eq!(attr_value("data-Upper", "x"), None);
    assert_eq!(attr_value(&format!("data-{}", "a".repeat(60)), "x"), None);
    assert_eq!(attr_value("data-x", &"v".repeat(2001)), None);
    for name in [
        "onclick",
        "background",
        "srcset",
        "src",
        "href",
        "formaction",
    ] {
        assert_eq!(attr_value(name, "x"), None, "{name}");
    }
}

#[test]
fn styles_keep_only_safe_declarations() {
    assert_eq!(
        style("color: red; font-size: 14px; position: absolute; text-align:center"),
        Some("color:red;font-size:14px;text-align:center".into())
    );
    for bad in [
        "background: url(x.png)",
        "background-image: x",
        "width: calc(100% - 1px)",
        "color: var(--x)",
        "margin-left: -20px",
        "margin-top: -.5em",
        "font-size: 200px",
        "font-size: 0.5px",
        "line-height: 300px",
        "width: 5000px",
        "color: red\\9",
        "color:",
        "nothing here",
        "color: expression(alert(1))",
    ] {
        assert_eq!(style(bad), None, "{bad}");
    }
    // A hex colour's digits aren't a size.
    assert_eq!(
        style("border: 1px solid #999999"),
        Some("border:1px solid #999999".into())
    );
    assert_eq!(style("line-height: 150%"), Some("line-height:150%".into()));
    let long = format!("font-family: {}", "a".repeat(301));
    assert_eq!(style(&long), None);
    assert_eq!(
        attr_value("style", "COLOR: Blue"),
        Some("color:Blue".into())
    );
}

#[test]
fn only_raster_data_pictures_are_kept() {
    assert_eq!(
        data_image(" DATA:image/PNG;base64,iVBO Rw0K\nGgo= "),
        Some("data:image/png;base64,iVBORw0KGgo=".into())
    );
    for bad in [
        "data:image/svg+xml;base64,PHN2Zz4=",
        "data:image/png,rawbytes",
        "data:text/html;base64,PGI+",
        "https://example.com/a.png",
        "data:image/png;base64,",
        "data:image/png;base64,abc$",
        "data:image/png;base64",
        // Judged by its bytes: an SVG or a cut-off header declared as PNG.
        "data:image/png;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciLz4=",
        "data:image/png;base64,iVBORw==",
    ] {
        assert_eq!(data_image(bad), None, "{bad}");
    }
    let huge = format!("data:image/png;base64,{}", "A".repeat(MAX_DATA_IMAGE));
    assert_eq!(data_image(&huge), None);
}
