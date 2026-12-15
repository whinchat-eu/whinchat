// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Which client a stored sign-in's flow refreshes with.

use super::*;

#[test]
fn each_flow_refreshes_with_the_client_that_signed_it_in() {
    let work = AuthConfig::for_flow(None);
    assert_eq!(work.client_id, "1fec8e78-bce4-4aaf-ab1b-5451cc387264");
    assert_eq!(work.tenant, "common");
    assert_eq!(work.origin, None);
    assert!(work.scope.contains("offline_access"));
    assert_eq!(
        AuthConfig::for_flow(Some("something-else")).client_id,
        work.client_id
    );
    assert_eq!(AuthConfig::default().client_id, work.client_id);

    let web = AuthConfig::for_flow(Some(TEAMS_WEB_FLOW));
    assert_eq!(web.client_id, spa::CLIENT_ID);
    assert_eq!(web.redirect_uri, spa::REDIRECT_URI);
    assert_eq!(web.origin, Some(spa::ORIGIN));
    assert_eq!(web.tenant, "organizations");
    assert_eq!(web.scope, spa::SIGN_IN_SCOPE);

    let live = AuthConfig::for_flow(Some(TEAMS_LIVE_FLOW));
    assert_eq!(live.client_id, spa::PERSONAL_CLIENT_ID);
    assert_eq!(live.redirect_uri, spa::PERSONAL_REDIRECT_URI);
    assert_eq!(live.origin, Some(spa::PERSONAL_ORIGIN));
    assert_eq!(live.tenant, "consumers");
    assert_eq!(live.scope, spa::PERSONAL_SIGN_IN_SCOPE);

    let device = AuthConfig::for_flow(Some(TEAMS_LIVE_DEVICE_FLOW));
    assert_eq!(device.client_id, PERSONAL_NATIVE_CLIENT_ID);
    assert_eq!(device.origin, None, "a native client sends no origin");
    assert_eq!(device.tenant, "consumers");
    assert!(device.scope.starts_with(skype::PERSONAL_AUTHZ_SCOPE));
}

#[test]
fn only_the_personal_flows_are_personal() {
    assert!(is_personal_flow(Some(TEAMS_LIVE_FLOW)));
    assert!(is_personal_flow(Some(TEAMS_LIVE_DEVICE_FLOW)));
    assert!(!is_personal_flow(Some(TEAMS_WEB_FLOW)));
    assert!(!is_personal_flow(Some("")));
    assert!(!is_personal_flow(None));
}
