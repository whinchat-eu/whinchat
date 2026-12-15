// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

use super::*;

/// Teams' URL proxy and media hosts over https; nothing else, nor
/// what isn't an address.
#[test]
fn only_teams_own_picture_hosts_are_shown() {
    for ok in [
        "https://urlp.asm.skype.com/v1/url/content?url=x",
        "https://urlp.sfbassets.com/x",
        "https://us-api.asm.skype.com/v1/objects/0-x/views/imgo",
        "https://eu.asyncgw.teams.microsoft.com/v1/objects/x",
    ] {
        assert!(thumbnail_allowed(ok), "{ok}");
    }
    for bad in [
        "http://urlp.asm.skype.com/x",
        "https://asm.skype.com.evil.example/x",
        "https://example.com/x.png",
        "not a url",
        "",
    ] {
        assert!(!thumbnail_allowed(bad), "{bad}");
    }
}
