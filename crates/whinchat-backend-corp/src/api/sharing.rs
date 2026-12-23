// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! The part of the app's `SharePoint` sharing that people's pictures need.

use crate::net::Capped as _;
use anyhow::{Context, Result};

/// Graph's address of someone's picture, by sign-in address (96 px).
pub fn user_photo_path(address: &str) -> String {
    let who: String = url::form_urlencoded::byte_serialize(address.as_bytes()).collect();
    format!("/users/{who}/photos/96x96/$value")
}

/// The picture `SharePoint`'s dialogs show for someone, by sign-in address:
/// their directory photo (Graph), or `None` when they have none (the
/// dialogs then show `SharePoint`'s grey figure, which the app draws).
pub async fn user_photo(
    client: &super::client::TeamsClient,
    address: &str,
) -> Result<Option<Vec<u8>>> {
    match client.graph_get(&user_photo_path(address)).await {
        Ok(resp) => {
            let bytes = resp.bytes_capped().await.context("Picture download")?;
            Ok((!bytes.is_empty()).then_some(bytes))
        }
        Err(e)
            if e.downcast_ref::<super::client::HttpError>()
                .is_some_and(|h| h.status == 404) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_photo_asks_graph_by_address() {
        assert_eq!(
            user_photo_path("ann.lee+x@contoso.com"),
            "/users/ann.lee%2Bx%40contoso.com/photos/96x96/$value"
        );
    }
}
