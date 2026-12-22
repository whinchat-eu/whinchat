//! What the window says about a failure besides the reason: what the person was doing, what to
//! do next, and a technical line for the fold "Details". The reason itself is the text of the
//! error key (`error-*` in `core.ftl`); this module only adds to it, so the many places that set an
//! error stay as they are.
//!
//! The technical line holds the error code, the situation and the version of the program. It never
//! holds an address, a name, a token or message text: it is built from fixed words only.

use serde_json::json;

/// The situations that are told with the error: a title above the reason.
pub const CONTEXTS: &[&str] = &["send", "sign-in"];

/// The text key of the next step for an error key; `None` when the reason says it already.
pub fn next_key(error_key: &str) -> Option<&'static str> {
    Some(match error_key {
        "error-generic" => "error-next-generic",
        "error-not-signed-in" | "error-session-expired" => "error-next-sign-in-again",
        "error-sign-in-declined" => "error-next-sign-in-declined",
        "error-sign-in-expired" => "error-next-sign-in-expired",
        "error-sign-in-blocked" => "error-next-organisation",
        "error-network" => "error-next-network",
        "error-rate-limited" => "error-next-rate-limited",
        "error-not-found" => "error-next-not-found",
        "error-permission-denied" => "error-next-permission",
        "error-invalid-input" => "error-next-input",
        "error-unsupported" => "error-next-unsupported",
        "error-insecure-connection" => "error-next-insecure",
        "error-account-exists" => "error-next-account-exists",
        "error-storage" => "error-next-storage",
        k if k.starts_with("error-policy-") => "error-next-organisation",
        _ => return None,
    })
}

/// The text key of the title for a situation; `None` for none or an unknown one.
pub fn context_key(context: &str) -> Option<&'static str> {
    match context {
        "send" => Some("error-ctx-send"),
        "sign-in" => Some("error-ctx-sign-in"),
        _ => None,
    }
}

/// The error JSON for QML: `{"title", "next", "detail"}`; empty text for what there is not.
/// `tr` translates a key. `""` when there is no error.
pub fn info_json(error_key: &str, context: &str, tr: &dyn Fn(&str) -> String) -> String {
    if error_key.is_empty() {
        return String::new();
    }
    let code = error_key.strip_prefix("error-").unwrap_or(error_key);
    let mut detail = format!("error={code}");
    if CONTEXTS.contains(&context) {
        detail.push_str("; during=");
        detail.push_str(context);
    }
    detail.push_str("; version=");
    detail.push_str(env!("CARGO_PKG_VERSION"));
    json!({
        "title": context_key(context).map_or_else(String::new, tr),
        "next": next_key(error_key).map_or_else(String::new, tr),
        "detail": detail,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(k: &str) -> String {
        format!("<{k}>")
    }

    #[test]
    fn every_main_error_has_a_next_step_and_the_json_carries_the_three_parts() {
        for key in [
            "error-generic",
            "error-session-expired",
            "error-network",
            "error-rate-limited",
            "error-insecure-connection",
            "error-storage",
            "error-policy-server",
        ] {
            assert!(next_key(key).is_some(), "{key}");
        }
        let v: serde_json::Value =
            serde_json::from_str(&info_json("error-network", "send", &tr)).unwrap();
        assert_eq!(v["title"], "<error-ctx-send>");
        assert_eq!(v["next"], "<error-next-network>");
        let detail = v["detail"].as_str().unwrap();
        assert!(detail.starts_with("error=network; during=send; version="));
    }

    #[test]
    fn no_error_gives_nothing_and_an_unknown_context_adds_nothing() {
        assert_eq!(info_json("", "send", &tr), "");
        let v: serde_json::Value =
            serde_json::from_str(&info_json("error-pgp-locked", "bogus", &tr)).unwrap();
        assert_eq!(v["title"], "");
        assert_eq!(v["next"], "", "the reason already says what to do");
        assert!(!v["detail"].as_str().unwrap().contains("during"));
    }
}
