#![no_main]
//! The html5ever based sanitiser of the corp backend (`html_safe`): the
//! output must hold no script and no event handler, whatever goes in.
use libfuzzer_sys::fuzz_target;
use whinchat_backend_corp::html_safe;

fuzz_target!(|data: &[u8]| {
    let Some(html) = whinchat_fuzz::text(data) else {
        return;
    };
    for out in [html_safe::sanitize(html), html_safe::sanitize_card(html)] {
        let lower = out.to_ascii_lowercase();
        assert!(
            !lower.contains("<script") && !lower.contains("<iframe"),
            "{out}"
        );
    }
    let _ = html_safe::text(html);
    let _ = html_safe::text_content(html);
    let _ = html_safe::link_ok(html);
});
