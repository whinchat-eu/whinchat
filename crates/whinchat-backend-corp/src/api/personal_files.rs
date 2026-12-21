// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The part of the app's personal-account file handling that files need.

/// The media store object id in an AMS view address
/// (`…/v1/objects/{id}/views/imgo`).
pub fn ams_object_id(url: &str) -> Option<String> {
    let rest = url.split("/v1/objects/").nth(1)?;
    let id = rest.split('/').next()?;
    (!id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .then(|| id.to_string())
}
