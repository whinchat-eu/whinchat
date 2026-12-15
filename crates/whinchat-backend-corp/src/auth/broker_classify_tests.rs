// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! How an Azure AD failure is reported to an embedded app.

use super::*;

#[test]
fn azure_ad_failures_are_classified_as_teams_reports_them() {
    let c = |m: &str| classify(&anyhow::anyhow!("{m}"));
    for m in [
        "invalid_grant: interaction_required",
        "consent_required",
        "login_required",
        "AADSTS65001: no consent",
        "AADSTS50076: MFA",
        "AADSTS50079",
        "AADSTS50058",
        "AADSTS700084: expired",
    ] {
        assert_eq!(
            c(m),
            (USER_INTERACTION_REQUIRED, "InteractionRequired", true),
            "{m}"
        );
    }
    for m in [
        "error sending request for url",
        "failed to send",
        "dns error: no host",
    ] {
        assert_eq!(c(m), (NO_NETWORK, "NoNetwork", false), "{m}");
    }
    for m in [
        "temporarily_unavailable",
        "HTTP 503",
        "Token endpoint (502)",
    ] {
        assert_eq!(c(m), (TRANSIENT_ERROR, "TransientError", false), "{m}");
    }
    assert_eq!(
        c("invalid_client"),
        (PERSISTENT_ERROR, "PersistentError", false)
    );
    // The cause chain counts too.
    let e = anyhow::anyhow!("AADSTS50076").context("Token request failed");
    assert_eq!(classify(&e).1, "InteractionRequired");
}
