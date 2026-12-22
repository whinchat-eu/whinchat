//! The organisation policy as the interface shows it (`App.policyJson`); the
//! rules themselves live in the `whinchat-policy` crate.

use serde_json::{Value, json};
use whinchat_policy::{LOCKABLE, PolicyView};

/// `{"present", "active", "files": [{name, description, ignored}], "warnings": [...],
/// "locked": {key: {value, source}}, "rules": [{id, value, source}]}`; see
/// `docs/gui-contract.md`. Read-only: the person cannot change any of it here.
pub fn view_json(view: &PolicyView) -> String {
    let p = view.policy();
    let files: Vec<Value> = p
        .files
        .iter()
        .map(|f| {
            json!({
                "name": f.name,
                "description": f.description,
                "ignored": f.ignored.clone().unwrap_or_default(),
            })
        })
        .collect();
    let mut locked = serde_json::Map::new();
    for key in LOCKABLE {
        if let Some(v) = view.forced(key) {
            locked.insert(
                (*key).to_string(),
                json!({"value": v, "source": view.source(key).unwrap_or("")}),
            );
        }
    }
    let mut rules: Vec<Value> = Vec::new();
    let mut rule = |id: &str, value: String| {
        let source = match id {
            "backends" | "servers-talk" | "servers-matrix" | "servers-teamserver" => {
                view.source(&id.replace("servers-", "servers."))
            }
            other => view.source(&other.replace('-', "_")),
        };
        rules.push(json!({"id": id, "value": value, "source": source.unwrap_or("")}));
    };
    if let Some(list) = &p.backends_allow {
        rule("backends", list.join(", "));
    }
    for backend in ["talk", "matrix", "teamserver"] {
        if let Some(lists) = p.servers.get(backend) {
            let all: Vec<String> = lists.iter().map(|l| l.join(", ")).collect();
            rule(&format!("servers-{backend}"), all.join(" + "));
        }
    }
    for (id, v) in [
        ("max-cache-days", p.max_cache_days),
        ("max-history-days", p.max_history_days),
        ("forced-self-delete-days", p.forced_self_delete_days),
    ] {
        if let Some(n) = v {
            rule(id, n.to_string());
        }
    }
    if p.require_proxy {
        rule("require-proxy", "required".into());
    }
    if !p.deny_hosts.is_empty() {
        rule("deny-hosts", p.deny_hosts.join(", "));
    }
    if p.mls_forbidden {
        rule("mls-forbidden", "forbidden".into());
    } else if p.mls_required {
        rule("mls-required", "required".into());
    }
    for (id, on) in [
        ("crash-reports", p.crash_reports_forbidden),
        ("ai", p.ai_forbidden),
        ("pgp-network", p.pgp_network_forbidden),
        ("strict-on-error", p.strict_on_error),
    ] {
        if on {
            rule(id, "forbidden".into());
        }
    }
    json!({
        "present": p.present(),
        "active": view.active(),
        "files": files,
        "warnings": p.warnings,
        "locked": locked,
        "rules": rules,
    })
    .to_string()
}

/// The policy as plain text for the support bundle. Server allowlists name
/// hosts, so they are only listed when `include_hosts`.
pub fn summary_text(view: &PolicyView, include_hosts: bool) -> String {
    let p = view.policy();
    if !p.present() {
        return "no policy files".into();
    }
    let mut out = String::new();
    for f in &p.files {
        match &f.ignored {
            None => out.push_str(&format!("file {}: applied\n", f.name)),
            Some(why) => out.push_str(&format!("file {}: ignored ({why})\n", f.name)),
        }
    }
    for key in LOCKABLE {
        if let Some(v) = view.forced(key) {
            out.push_str(&format!("locked {key} = {v}\n"));
        }
    }
    if let Some(list) = &p.backends_allow {
        out.push_str(&format!("backends allowed: {}\n", list.join(", ")));
    }
    for (backend, lists) in &p.servers {
        if include_hosts {
            for l in lists {
                out.push_str(&format!("servers {backend}: {}\n", l.join(", ")));
            }
        } else {
            out.push_str(&format!("servers {backend}: {} list(s)\n", lists.len()));
        }
    }
    if include_hosts && !p.deny_hosts.is_empty() {
        out.push_str(&format!(
            "network deny hosts: {}\n",
            p.deny_hosts.join(", ")
        ));
    }
    for (name, v) in [
        ("max cache days", p.max_cache_days),
        ("max history days", p.max_history_days),
        ("forced self-delete days", p.forced_self_delete_days),
    ] {
        if let Some(n) = v {
            out.push_str(&format!("{name}: {n}\n"));
        }
    }
    for (name, on) in [
        ("plugins forbidden", p.plugins_forbidden),
        ("crash reports forbidden", p.crash_reports_forbidden),
        ("ai forbidden", p.ai_forbidden),
        ("pgp network forbidden", p.pgp_network_forbidden),
        ("mls forbidden", p.mls_forbidden),
        ("mls required", p.mls_required),
        ("proxy required", p.require_proxy),
        ("strict on error", p.strict_on_error),
    ] {
        out.push_str(&format!("{name}: {on}\n"));
    }
    for w in &p.warnings {
        out.push_str(&format!("warning: {w}\n"));
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_policy_is_an_empty_view() {
        let v: Value = serde_json::from_str(&view_json(&PolicyView::none())).unwrap();
        assert_eq!(v["present"], false);
        assert_eq!(v["active"], false);
        assert!(v["locked"].as_object().unwrap().is_empty());
        assert!(v["rules"].as_array().unwrap().is_empty());
    }

    #[test]
    fn the_proxy_rules_are_listed_and_the_summary_names_them() {
        let policy = whinchat_policy::Policy {
            files: vec![whinchat_policy::FileState {
                name: "10-test.toml".into(),
                description: String::new(),
                ignored: None,
            }],
            require_proxy: true,
            deny_hosts: vec!["*.corp.example".into()],
            ..Default::default()
        };
        let view = PolicyView::from(policy);
        let v: Value = serde_json::from_str(&view_json(&view)).unwrap();
        let rules = v["rules"].as_array().unwrap();
        let find = |id: &str| rules.iter().find(|r| r["id"] == id).unwrap();
        assert_eq!(find("require-proxy")["value"], "required");
        assert_eq!(find("deny-hosts")["value"], "*.corp.example");
        // Host names are only in the support bundle when the person includes them.
        assert!(summary_text(&view, false).contains("proxy required: true"));
        assert!(!summary_text(&view, false).contains("corp.example"));
        assert!(summary_text(&view, true).contains("network deny hosts: *.corp.example"));
        // A required proxy keeps a library that cannot use one from connecting.
        assert!(view.check_transport_proxy("telegram", false).is_err());
        assert!(view.check_transport_proxy("telegram", true).is_ok());
        assert!(view.check_transport_proxy("talk", false).is_ok());
    }
}
