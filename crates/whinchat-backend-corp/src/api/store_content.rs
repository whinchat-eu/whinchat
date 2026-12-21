// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The part of the app's store content that tabs need.

/// Whether an app shows in an in-meeting app picker (Teams' worker, Teams
/// 26334: `ze` picks the tab context "`MeetingSidePanel`" whenever the picker
/// has a call, and `Se` then finds the app's tab): a gallery
/// (configurable) tab in `scope` whose context includes meetingSidePanel or
/// whose `meetingSurfaces` include sidePanel, or a static tab in `scope`
/// whose context includes meetingSidePanel. A tab without contexts doesn't
/// count here (it does everywhere else).
pub fn meeting_side_panel(def: &serde_json::Value, scope: &str) -> bool {
    let list = |t: &serde_json::Value, k: &str| -> Vec<String> {
        t.get(k)
            .and_then(|c| c.as_array())
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_str().map(str::to_lowercase))
            .collect()
    };
    let in_scope = |t: &serde_json::Value| {
        list(t, "scopes")
            .iter()
            .any(|s| s.eq_ignore_ascii_case(scope))
    };
    let side_panel =
        |t: &serde_json::Value| list(t, "context").iter().any(|c| c == "meetingsidepanel");
    let tabs = |k: &str| {
        def.get(k)
            .and_then(|l| l.as_array())
            .cloned()
            .unwrap_or_default()
    };
    ["galleryTabs", "configurableTabs"]
        .iter()
        .flat_map(|k| tabs(k))
        .any(|t| {
            in_scope(&t)
                && (side_panel(&t) || list(&t, "meetingSurfaces").iter().any(|s| s == "sidepanel"))
        })
        || tabs("staticTabs")
            .iter()
            .any(|t| in_scope(t) && side_panel(t))
}
