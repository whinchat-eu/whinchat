// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! People search and 1:1 chat ids.

use crate::instance::Scoped;
use crate::net::Capped as _;
use anyhow::{Context, Result};

use super::client::TeamsClient;

/// A person from the directory.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Person {
    /// AAD object id.
    pub id: String,
    pub name: String,
    pub mail: String,
    pub job_title: String,
}

/// Search the organisation's directory by name or e-mail (you left out).
pub async fn search_people(client: &TeamsClient, query: &str) -> Result<Vec<Person>> {
    search_directory(client, query, false).await
}

/// Search the directory, with you among the results when `include_me`
/// (Teams' status message picker suggests you too).
pub async fn search_directory(
    client: &TeamsClient,
    query: &str,
    include_me: bool,
) -> Result<Vec<Person>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    // $search terms are quoted; quotes and backslashes inside are dropped.
    let term: String = q.chars().filter(|c| *c != '"' && *c != '\\').collect();
    let search = format!("\"displayName:{term}\" OR \"mail:{term}\"");
    let path = format!(
        "/users?$search={}&$top=10&$select=id,displayName,mail,jobTitle",
        url::form_urlencoded::byte_serialize(search.as_bytes()).collect::<String>()
    );
    let v: serde_json::Value = client
        .graph_get_with(&path, &[("ConsistencyLevel", "eventual")])
        .await?
        .json_capped()
        .await
        .context("People search reply")?;
    let me = client.object_id().unwrap_or_default();
    Ok(v.get("value")
        .and_then(|x| x.as_array())
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let s = |k: &str| {
                p.get(k)
                    .and_then(|x| x.as_str())
                    .unwrap_or_default()
                    .to_string()
            };
            let id = s("id");
            (!id.is_empty() && (include_me || !id.eq_ignore_ascii_case(&me))).then(|| Person {
                id,
                name: s("displayName"),
                mail: s("mail"),
                job_title: s("jobTitle"),
            })
        })
        .collect())
}

/// The 1:1 chat id Teams uses for two users: their object ids, sorted.
pub fn one_on_one_chat_id(a: &str, b: &str) -> String {
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    let (x, y) = if a <= b { (a, b) } else { (b, a) };
    format!("19:{x}_{y}@unq.gbl.spaces")
}

/// Microsoft's privacy statement: what Teams links when the tenant names
/// none of its own.
pub const MICROSOFT_PRIVACY_STATEMENT: &str = "https://go.microsoft.com/fwlink/p/?linkid=857875";

/// A privacy profile's statement link (`{"statementUrl": …}`), when it
/// names an https one.
fn privacy_statement_from(profile: &serde_json::Value) -> Option<String> {
    profile
        .get("statementUrl")
        .and_then(|u| u.as_str())
        .filter(|u| u.starts_with("https://"))
        .map(str::to_string)
}

/// The privacy statement Teams links from recording, transcript and RTT
/// notices: the tenant's (its privacy profile, as Teams reads it from the
/// middle tier), else Microsoft's.
pub async fn privacy_statement_url(client: &TeamsClient) -> String {
    let profile = async {
        let mt = client.middle_tier_url()?;
        let token = middle_tier_token().await.ok()?;
        let resp = client
            .http()
            .get(format!("{mt}/beta/tenant/privacyProfile"))
            .bearer_auth(token)
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            tracing::debug!(status = resp.status().as_u16(), "tenant privacy profile");
            return None;
        }
        resp.json_capped::<serde_json::Value>().await.ok()
    }
    .await;
    profile
        .as_ref()
        .and_then(privacy_statement_from)
        .unwrap_or_else(|| MICROSOFT_PRIVACY_STATEMENT.to_string())
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    #[test]
    fn short_names_as_teams() {
        use super::short_name;
        assert_eq!(short_name("en-us", "Test 2", "OST", "OST Test 2"), "OST");
        assert_eq!(
            short_name("en-us", "Example", "Rudy", "Rudy Example"),
            "Rudy"
        );
        assert_eq!(
            short_name("en-us", "Example", "Rudy", "Example, Rudy (IT)"),
            "Example, Rudy"
        );
        assert_eq!(short_name("en-us", "", "", "Someone"), "Someone");
        assert_eq!(
            short_name("ja-jp", "山田（営業）", "太郎", "山田 太郎"),
            "山田"
        );
    }

    use super::*;

    #[test]
    fn a_tenants_privacy_statement_wins_over_microsofts() {
        let tenant =
            serde_json::json!({"statementUrl": "https://contoso.com/privacy", "contactEmail": ""});
        assert_eq!(
            privacy_statement_from(&tenant).as_deref(),
            Some("https://contoso.com/privacy")
        );
        assert_eq!(
            privacy_statement_from(&serde_json::json!({"statementUrl": ""})),
            None
        );
        assert_eq!(
            privacy_statement_from(&serde_json::json!({"statementUrl": "javascript:x"})),
            None
        );
    }

    #[test]
    fn chat_id_matches_teams_ordering() {
        // The live chat between the test account and Rudy.
        let me = "00000000-0000-4000-8000-000000000001";
        let them = "00000000-0000-4000-8000-000000000009";
        let expected = "19:00000000-0000-4000-8000-000000000001_00000000-0000-4000-8000-000000000009@unq.gbl.spaces";
        assert_eq!(one_on_one_chat_id(me, them), expected);
        assert_eq!(one_on_one_chat_id(them, me), expected);
    }
}

/// Whose picture to fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhotoOwner {
    /// A person, by Entra object id.
    User,
    /// A team, by its group id.
    Team,
    /// Someone known only by name (a meeting guest): Teams' initials
    /// picture for that name (`defaultProfilePictureV2`).
    Named,
    /// A group chat without its own picture, by thread id: Teams' picture
    /// of its members in a split circle (`mergedProfilePicturev2`).
    Chat,
    /// A person known by mail address (an event's organizer): their
    /// directory entry's picture, as Teams' calendar shows it.
    Mail,
    /// Someone on Teams free, by their MRI's id (`live:.cid.…`): the work
    /// client asks for their picture under its own user, as for a work
    /// user (`{me}/profilepicturev2/8:live:.cid.…`, live check 2026-11-27).
    Consumer,
    /// Someone in `SharePoint`'s sharing dialogs, by sign-in address: their
    /// directory photo, or none (no initials picture: the dialogs show
    /// `SharePoint`'s grey figure, as Copy link's pictures, the people picker
    /// and Manage Access show them in Teams, 2026-12-08).
    SharePoint,
}

/// A person's object id from their mail address (Graph: the address as
/// their sign-in name, else their mail).
pub async fn user_id_by_mail(client: &TeamsClient, address: &str) -> Result<String> {
    anyhow::ensure!(
        address.contains('@')
            && address.len() < 256
            && address
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"@._-+'".contains(&b)),
        "Not a mail address"
    );
    let enc: String = url::form_urlencoded::byte_serialize(address.as_bytes()).collect();
    if let Ok(r) = client.graph_get(&format!("/users/{enc}?$select=id")).await
        && let Ok(v) = r.json_capped::<serde_json::Value>().await
        && let Some(id) = v["id"].as_str()
    {
        return Ok(id.to_string());
    }
    let q: String = url::form_urlencoded::byte_serialize(
        format!("mail eq '{}'", address.replace('\'', "''")).as_bytes(),
    )
    .collect();
    let v: serde_json::Value = client
        .graph_get(&format!("/users?$filter={q}&$select=id&$top=1"))
        .await?
        .json_capped()
        .await?;
    v["value"][0]["id"]
        .as_str()
        .map(str::to_string)
        .context("No such person in the directory")
}

/// The Teams user a phone number belongs to, if any (Teams' pstnAssignment
/// resolver: `GET {mt}/beta/phone/numbers/{E.164}/teamsidentity`, asked
/// as a number is picked in a call's People picker; Teams then rings that
/// user, TASK-0347). None when the number is no one's (404 "Phone is not
/// found", checked with test-account1 2026-12-06).
pub async fn phone_teams_identity(client: &TeamsClient, number: &str) -> Result<Option<String>> {
    anyhow::ensure!(
        number.strip_prefix('+').is_some_and(|d| !d.is_empty()
            && d.len() <= 20
            && d.bytes().all(|b| b.is_ascii_digit())),
        "Not an E.164 number"
    );
    let mt = client.middle_tier_url().context("No middle-tier address")?;
    let token = middle_tier_token().await?;
    let resp = client
        .http()
        .get(format!("{mt}/beta/phone/numbers/{number}/teamsidentity"))
        .bearer_auth(token)
        .send()
        .await
        .context("Phone number lookup")?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    anyhow::ensure!(
        resp.status().is_success(),
        "Phone number lookup: HTTP {}",
        resp.status().as_u16()
    );
    let v: serde_json::Value = resp.json_capped().await.context("Phone number lookup")?;
    Ok(teams_identity_mri(&v))
}

/// The person a teamsidentity answer names (`{mri, objectId}`): a work
/// account's MRI (`8:orgid:`), or their object id as one. Nothing else (a
/// personal, guest-style or bot id): the number is rung as a number then.
pub fn teams_identity_mri(v: &serde_json::Value) -> Option<String> {
    if let Some(mri) = v["mri"]
        .as_str()
        .filter(|m| crate::identity::is_work_mri(m))
    {
        return Some(mri.to_string());
    }
    v["objectId"]
        .as_str()
        .map(|o| format!("8:orgid:{o}"))
        .filter(|m| crate::identity::is_work_mri(m))
}

/// The Teams user a typed number belongs to, as Teams' call People picker
/// shows it in place of the number (869978 pstnLookupHelper, Teams 26304:
/// pstnAssignment, then the user's profile; a user the profile doesn't
/// know leaves the number): their MRI, name and the address's name in
/// capitals. None when the number is no one's.
pub async fn phone_person(
    client: &TeamsClient,
    number: &str,
) -> Result<Option<super::contacts::Candidate>> {
    let Some(mri) = phone_teams_identity(client, number).await? else {
        return Ok(None);
    };
    let records = short_profile_records(client, std::slice::from_ref(&mri)).await?;
    Ok(records
        .iter()
        .find(|r| {
            r["mri"]
                .as_str()
                .is_some_and(|m| m.eq_ignore_ascii_case(&mri))
        })
        .and_then(|r| phone_person_from(&mri, r)))
}

/// [`phone_person`]'s row from the user's short profile: None when the
/// profile has no name (Teams' isUnknownUser).
pub fn phone_person_from(
    mri: &str,
    profile: &serde_json::Value,
) -> Option<super::contacts::Candidate> {
    let g = |k: &str| profile[k].as_str().unwrap_or_default().to_string();
    let name = g("displayName");
    if name.is_empty() || !crate::identity::is_work_mri(mri) {
        return None;
    }
    let mail = [g("email"), g("mail"), g("userPrincipalName")]
        .into_iter()
        .find(|m| !m.is_empty())
        .unwrap_or_default();
    Some(super::contacts::Candidate {
        mri: mri.to_string(),
        object_id: crate::identity::work_object_id(mri)
            .unwrap_or_default()
            .to_string(),
        name,
        detail: mail.split('@').next().unwrap_or_default().to_uppercase(),
        upn: g("userPrincipalName"),
        mail,
        ..Default::default()
    })
}

/// The members a group chat's picture shows (Teams' chat list, measured on
/// winpc 2026-11-15): the other people (not you, not bots), by display
/// name, the first three.
pub fn group_picture_members(mut people: Vec<(String, String)>, me: &str) -> Vec<(String, String)> {
    people.retain(|(mri, name)| {
        mri.starts_with("8:") && !mri.eq_ignore_ascii_case(me) && !name.is_empty()
    });
    people.sort_by(|a, b| {
        a.1.to_lowercase()
            .cmp(&b.1.to_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });
    people.truncate(3);
    people
}

/// The middle tier's `usersInfo` for those members, as Teams sends it.
pub fn merged_picture_users(members: &[(String, String)]) -> String {
    serde_json::Value::Array(
        members
            .iter()
            .map(|(mri, name)| serde_json::json!({ "userId": mri, "displayName": name, "avatarETag": "SignIn_1793893262864" }))
            .collect(),
    )
    .to_string()
}

/// Whether a Teams free MRI's id (`live:.cid.0ca2…`, `live:skypename`)
/// is safe in a request path: its kind, a colon, then letters, digits and
/// `.`, `_`, `-` only.
/// A Teams free person's Microsoft account picture address, as Teams free
/// passes it to `profilepicturev2` (`imageUri`, from their profile's
/// `imageUri`): `https://substrate.office.com/profile/v1.0/users/cid:<CID>/
/// image/$value?hashKey=''` for an `8:live:.cid.<cid>` MRI (the cid upper
/// case, 16 digits).
pub fn consumer_image_uri(mri: &str) -> Option<String> {
    let cid = mri.strip_prefix("8:live:.cid.")?;
    (!cid.is_empty() && cid.len() <= 16 && cid.bytes().all(|b| b.is_ascii_hexdigit())).then(|| {
        format!(
            "https://substrate.office.com/profile/v1.0/users/cid:{:0>16}/image/$value?hashKey=''",
            cid.to_ascii_uppercase()
        )
    })
}

pub fn consumer_id_ok(id: &str) -> bool {
    id.split_once(':').is_some_and(|(kind, rest)| {
        !kind.is_empty()
            && kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            && !rest.is_empty()
            && rest.len() <= 128
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && !rest.contains("..")
    })
}

/// A middle-tier token (audience api.spaces.skype.com), reused until close
/// to expiry so pictures don't each mint one (the sign-in's own token
/// cache, which signing out clears).
pub(crate) async fn middle_tier_token() -> Result<String> {
    // A personal account's middle-tier token (Teams free's `mtsvc.fl`
    // audience) is its primary token, kept fresh with the others.
    let config = crate::config::Config::load()?;
    if config
        .identity()
        .is_some_and(super::super::identity::AccountIdentity::is_personal)
    {
        return crate::auth::TokenStore::get_access_token(&config)
            .filter(|t| !t.is_expired())
            .map(|t| t.token)
            .context("The personal account's middle-tier token has expired");
    }
    crate::auth::oauth::access_token_for("https://api.spaces.skype.com/.default").await
}

/// A person's or team's picture as Teams shows it, from the Teams
/// middle-tier picture service: the profile photo, or the initials image
/// Teams generates (in its own colours) when there is none. `None` when the
/// service has nothing; the app then draws initials itself.
pub async fn photo(
    client: &TeamsClient,
    owner: PhotoOwner,
    id: &str,
    display_name: &str,
) -> Result<Option<Vec<u8>>> {
    if owner == PhotoOwner::SharePoint {
        return super::sharing::user_photo(client, id).await;
    }
    let base = client
        .middle_tier_url()
        .context("No Teams middle-tier endpoint")?;
    let name: String = url::form_urlencoded::byte_serialize(display_name.as_bytes()).collect();
    // By mail: the person's directory id, then their picture.
    let resolved;
    let (owner, id) = if owner == PhotoOwner::Mail {
        resolved = user_id_by_mail(client, id).await?;
        (PhotoOwner::User, resolved.as_str())
    } else {
        (owner, id)
    };
    let url = if owner == PhotoOwner::Chat {
        // A group chat: its members (the chat service) and their names
        // (one short-profile request), then the merged picture (64 px, as
        // Teams asks for it).
        anyhow::ensure!(
            id.starts_with("19:") && !id.contains(['/', '?', '#']),
            "Not a chat id"
        );
        let me = client.self_mri().context("No signed-in user")?;
        let ids = super::chat::thread_member_ids(client, id).await?;
        let names: Vec<(String, String)> = short_profiles(client, &ids).await.unwrap_or_default();
        let members = group_picture_members(names, &me);
        anyhow::ensure!(!members.is_empty(), "No members to draw");
        let users: String =
            url::form_urlencoded::byte_serialize(merged_picture_users(&members).as_bytes())
                .collect();
        format!(
            "{base}/beta/users/{}/mergedProfilePicturev2?usersInfo={users}&size=HR64x64",
            crate::identity::mri_id(&me)
        )
    } else if owner == PhotoOwner::Named {
        if display_name.trim().is_empty() {
            anyhow::bail!("No name to draw");
        }
        // Teams asks for a guest's picture by name (HR64 for its 32 px
        // avatars); 196 px keeps it sharp at every size the app draws.
        format!("{base}/beta/users/defaultProfilePictureV2?displayname={name}&size=HR196x196")
    } else if client.is_personal() && matches!(owner, PhotoOwner::Consumer | PhotoOwner::User) {
        // Teams free's client: `users/{mri}/profilepicturev2` on its own
        // middle tier, for Teams free people and work users alike.
        let mri = crate::identity::user_mri(id);
        // (Your own picture is asked for by your object ID, which for a
        // personal account is `00000000-0000-0000-<cid>`: that's your
        // `8:live:.cid.<cid>` MRI.)
        let mri = crate::identity::work_object_id(&mri)
            .and_then(crate::identity::personal_cid)
            .map(|cid| format!("8:live:.cid.{cid}"))
            .unwrap_or(mri);
        let id = crate::identity::mri_id(&mri);
        let ok = if crate::identity::is_consumer_mri(&mri) {
            consumer_id_ok(id) || crate::identity::is_skype_name(id)
        } else {
            crate::identity::work_object_id(&mri).is_some_and(|o| uuid::Uuid::parse_str(o).is_ok())
        };
        anyhow::ensure!(ok, "Not a person's id");
        // (A Teams free person's own picture comes only with its Microsoft
        // account image address, as Teams free asks; without it the
        // service draws the initials even after Change profile picture.)
        let image = consumer_image_uri(&mri).map_or_default(|u| {
            format!(
                "&imageUri={}",
                url::form_urlencoded::byte_serialize(u.as_bytes()).collect::<String>()
            )
        });
        format!("{base}/beta/users/{mri}/profilepicturev2?displayname={name}{image}&size=HR196x196")
    } else if owner == PhotoOwner::Consumer {
        let mri = crate::identity::user_mri(id);
        anyhow::ensure!(
            crate::identity::is_consumer_mri(&mri) && consumer_id_ok(id),
            "Not a Teams free id"
        );
        let me = client.object_id().context("No signed-in user")?;
        format!("{base}/beta/users/{me}/profilepicturev2/{mri}?displayname={name}&size=HR196x196")
    } else {
        if id.len() != 36 || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            anyhow::bail!("Not an object id");
        }
        let me = client.object_id().context("No signed-in user")?;
        // 196 px is sharp for every avatar size (up to the 144 px call stage
        // at 1.5x scaling); teams come at one fixed size.
        let path = match owner {
            PhotoOwner::Team => format!("teams/{id}?displayName={name}"),
            _ => format!(
                "{}?displayname={name}&size=HR196x196",
                crate::identity::work_user_mri(id)
            ),
        };
        format!("{base}/beta/users/{me}/profilepicturev2/{path}")
    };
    let token = middle_tier_token().await?;
    let req = client.http().get(&url);
    // Teams free's pictures are read with the cookie its middle tier sets
    // (`POST {mt}/beta/imageauth/cookie`); a bearer alone gets 401.
    // (Since 2026-11 the service also wants the page's origin, as a
    // browser sends it: the cookie request without one is refused 403
    // "Cookie will not return as request does not contains origin
    // information.", the picture 401.)
    let req = if client.is_personal() {
        let origin = web_origin(&base);
        req.header(
            reqwest::header::COOKIE,
            picture_cookie(client, &base, &token).await?,
        )
        .header(reqwest::header::ORIGIN, origin.as_str())
        .header(reqwest::header::REFERER, format!("{origin}/v2/"))
    } else {
        req.bearer_auth(token)
    };
    let resp = req.send().await.context("Picture request")?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    if !status.is_success() {
        anyhow::bail!("Picture request failed: HTTP {}", status.as_u16());
    }
    let bytes = resp.bytes_capped().await.context("Picture download")?;
    Ok((!bytes.is_empty()).then_some(bytes))
}

type TflProfiles = std::collections::HashMap<String, (std::time::Instant, serde_json::Value)>;
type TflInviters =
    std::collections::HashMap<String, (std::time::Instant, Option<serde_json::Value>)>;
/// Teams free profiles by MRI ([`tfl_profiles`]).
static TFL_PROFILES: Scoped<std::sync::Mutex<Option<TflProfiles>>> =
    Scoped::new(|| std::sync::Mutex::new(None));
/// Teams free inviters by person and chat ([`tfl_inviter`]).
static TFL_INVITERS: Scoped<std::sync::Mutex<Option<TflInviters>>> =
    Scoped::new(|| std::sync::Mutex::new(None));

/// Forget the Teams free profiles and inviters read (signing out or in:
/// they are the account's).
pub(crate) fn forget_tfl_profiles() {
    *TFL_PROFILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    *TFL_INVITERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// The picture cookie kept by [`picture_cookie`], with when it came.
static PICTURE_COOKIE: Scoped<std::sync::Mutex<Option<(String, std::time::Instant)>>> =
    Scoped::new(|| std::sync::Mutex::new(None));

/// Forget the picture cookie (signing out or in: it is the account's).
pub(crate) fn forget_picture_cookie() {
    *PICTURE_COOKIE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// The cookie Teams free's middle tier wants on picture requests, from
/// `POST {mt}/beta/imageauth/cookie` (bearer plus Skype token, empty body,
/// as Teams free's web client asks for it); kept for half an hour, until
/// the sign-in changes.
async fn picture_cookie(client: &TeamsClient, base: &str, token: &str) -> Result<String> {
    use std::time::{Duration, Instant};
    if let Some((c, at)) = PICTURE_COOKIE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        && at.elapsed() < Duration::from_mins(30)
    {
        return Ok(c.clone());
    }
    let req = client
        .http()
        .post(format!("{base}/beta/imageauth/cookie"))
        .header("x-ms-client-type", "web")
        .header(reqwest::header::ORIGIN, web_origin(base))
        .header(reqwest::header::CONTENT_LENGTH, "0");
    let resp = client
        .middle_tier_auth(req, token)
        .send()
        .await?
        .error_for_status()
        .context("Picture cookie")?;
    let cookie = cookie_pairs(
        resp.headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok()),
    );
    anyhow::ensure!(!cookie.is_empty(), "No picture cookie");
    *PICTURE_COOKIE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some((cookie.clone(), Instant::now()));
    Ok(cookie)
}

/// The web client's origin for a middle tier address
/// (`https://teams.live.com/api/mt` → `https://teams.live.com`).
fn web_origin(base: &str) -> String {
    url::Url::parse(base)
        .ok()
        .map(|u| u.origin().ascii_serialization())
        .filter(|o| o.starts_with("https://"))
        .unwrap_or_else(|| "https://teams.live.com".to_string())
}

/// `Set-Cookie` values as one `Cookie` header (their `name=value` parts).
fn cookie_pairs<'a>(set: impl Iterator<Item = &'a str>) -> String {
    set.filter_map(|c| c.split(';').next())
        .map(str::trim)
        .filter(|c| c.contains('=') && !c.starts_with('='))
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod group_picture_tests {
    use super::*;

    #[test]
    fn a_numbers_teams_identity_is_its_users_mri() {
        // Teams' pstnAssignment answer {id, objectId, mri} (TASK-0347).
        assert_eq!(
            teams_identity_mri(
                &serde_json::json!({ "mri": "8:orgid:00000000-0000-4000-8000-000000000003", "objectId": "x" })
            ),
            Some("8:orgid:00000000-0000-4000-8000-000000000003".to_string())
        );
        assert_eq!(
            teams_identity_mri(
                &serde_json::json!({ "objectId": "00000000-0000-4000-8000-000000000003" })
            ),
            Some("8:orgid:00000000-0000-4000-8000-000000000003".to_string())
        );
        assert_eq!(
            teams_identity_mri(&serde_json::json!({ "mri": "4:+1", "objectId": "../x" })),
            None
        );
        assert_eq!(
            teams_identity_mri(
                &serde_json::json!({ "errorCode": "NotFound", "message": "Phone is not found" })
            ),
            None
        );
        // Only a work account rings in the number's place (TASK-0568).
        for mri in ["8:live:.cid.1", "28:bot", "8:orgid:x/y", "8:orgid:"] {
            assert_eq!(
                teams_identity_mri(&serde_json::json!({ "mri": mri })),
                None,
                "{mri}"
            );
        }
    }

    #[test]
    fn a_numbers_user_shows_with_their_name() {
        let mri = "8:orgid:00000000-0000-4000-8000-000000000003";
        let p = phone_person_from(
            mri,
            &serde_json::json!({ "mri": mri, "displayName": "OST Test 3",
                                 "userPrincipalName": "test-account3@example.com" }),
        )
        .unwrap();
        assert_eq!(p.mri, mri);
        assert_eq!(p.name, "OST Test 3");
        assert_eq!(p.detail, "TEST-ACCOUNT3");
        assert_eq!(p.object_id, "00000000-0000-4000-8000-000000000003");
        // A profile without a name is an unknown user: the number stays.
        assert!(phone_person_from(mri, &serde_json::json!({ "mri": mri })).is_none());
        assert!(
            phone_person_from("8:live:.cid.1", &serde_json::json!({ "displayName": "x" }))
                .is_none()
        );
    }

    #[test]
    fn origin_of_the_middle_tier() {
        assert_eq!(
            web_origin("https://teams.live.com/api/mt"),
            "https://teams.live.com"
        );
        assert_eq!(web_origin("not a url"), "https://teams.live.com");
    }

    #[test]
    fn consumer_picture_address() {
        assert_eq!(
            consumer_image_uri("8:live:.cid.1a2b3c4d5e6f7081").as_deref(),
            Some(
                "https://substrate.office.com/profile/v1.0/users/cid:1A2B3C4D5E6F7081/image/$value?hashKey=''"
            )
        );
        // (The cid is 16 digits there, as Teams free writes Personal 2's.)
        assert_eq!(
            consumer_image_uri("8:live:.cid.a1b2c3d4e5f6071").as_deref(),
            Some(
                "https://substrate.office.com/profile/v1.0/users/cid:0A1B2C3D4E5F6071/image/$value?hashKey=''"
            )
        );
        assert_eq!(consumer_image_uri("8:live:someone"), None);
        assert_eq!(consumer_image_uri("8:live:.cid.x/../y"), None);
    }

    #[test]
    fn teams_free_profiles_read_as_short_profiles() {
        // fetchTflProfiles' answers for Personal 2 seen from test-account1
        // (2026-11-27): by MRI, and as the one who started a chat.
        let plain = serde_json::json!({"skypeId":"live:.cid.a1b2c3d4e5f6071","isShortProfile":false,"userPrincipalName":"live:.cid.a1b2c3d4e5f6071","emailsInfo":[],"accountEnabled":true,"displayName":"OST Personal 2","type":"TflConsumer","mri":"8:live:.cid.a1b2c3d4e5f6071"});
        let p = tfl_profile_record(&plain).unwrap();
        assert_eq!(p["mri"], "8:live:.cid.a1b2c3d4e5f6071");
        assert_eq!(p["displayName"], "OST Personal 2");
        assert_eq!(p["email"], "");
        assert_eq!(p["emailPrivate"], false);
        let inviter = serde_json::json!({"skypeId":"live:.cid.a1b2c3d4e5f6071","emailsInfo":[{"address":"personal2@outlook.test","visibility":"Private"}],"displayName":"OST Personal 2","type":"TflConsumer","mri":"8:live:.cid.a1b2c3d4e5f6071"});
        let p = tfl_profile_record(&inviter).unwrap();
        assert_eq!(p["email"], "personal2@outlook.test");
        assert_eq!(p["emailPrivate"], true);
        // The MRI from the Skype id when it's left out; work users aren't
        // Teams free people.
        let p = tfl_profile_record(&serde_json::json!({"skypeId":"live:abc","displayName":"A"}))
            .unwrap();
        assert_eq!(p["mri"], "8:live:abc");
        assert!(
            tfl_profile_record(&serde_json::json!({"mri":"8:orgid:x","displayName":"W"})).is_none()
        );
    }

    #[test]
    fn picture_cookies_and_listed_emails() {
        assert_eq!(
            cookie_pairs(
                [
                    "authtoken=abc; Path=/; Secure; HttpOnly",
                    "skypetoken_asm=x=y; Path=/",
                    "bad"
                ]
                .into_iter()
            ),
            "authtoken=abc; skypetoken_asm=x=y"
        );
        // fetchShortProfile on Teams free's middle tier (2026-11-28).
        let p = with_listed_email(
            serde_json::json!({"mri":"8:live:.cid.1a2b3c4d5e6f7081","userPrincipalName":"live:.cid.1a2b3c4d5e6f7081","emailsInfo":[{"address":"personal1@outlook.test"}],"displayName":"OST Personal 1","type":"TFLUser"}),
        );
        assert_eq!(p["email"], "personal1@outlook.test");
        assert_eq!(p["emailPrivate"], false);
        let p = with_listed_email(
            serde_json::json!({"emailsInfo":[{"address":"a@example.org","visibility":"Private"}]}),
        );
        assert_eq!(p["emailPrivate"], true);
        let p = with_listed_email(
            serde_json::json!({"email":"w@example.com","emailsInfo":[{"address":"a@example.org"}]}),
        );
        assert_eq!(p["email"], "w@example.com");
    }

    #[test]
    fn teams_free_ids_are_safe_in_picture_paths() {
        assert!(consumer_id_ok("live:.cid.a1b2c3d4e5f6071"));
        assert!(consumer_id_ok("live:some_skype-name.1"));
        assert!(!consumer_id_ok("live:"));
        assert!(!consumer_id_ok("live:.cid/../me"));
        assert!(!consumer_id_ok("live:x?y=1"));
        assert!(!consumer_id_ok("live:a..b"));
        assert!(!consumer_id_ok("Live:x") && !consumer_id_ok(":x"));
    }

    #[test]
    fn group_pictures_show_the_first_three_others_by_name() {
        let me = "8:orgid:00000000-0000-4000-8000-000000000001";
        let people = vec![
            (me.to_string(), "OST Test 1".to_string()),
            ("8:orgid:00061467".to_string(), "OST Test 2".to_string()),
            ("8:orgid:f20421b0".to_string(), "OST Guest 01".to_string()),
            ("28:00061476".to_string(), "Polls".to_string()),
            ("8:orgid:21ffda01".to_string(), "OST Guest 02".to_string()),
            ("8:orgid:aaaa".to_string(), "Zed".to_string()),
        ];
        let got = group_picture_members(people, me);
        assert_eq!(
            got.iter().map(|p| p.1.as_str()).collect::<Vec<_>>(),
            ["OST Guest 01", "OST Guest 02", "OST Test 2"]
        );
        assert!(merged_picture_users(&got[..1]).contains(r#""displayName":"OST Guest 01""#));
    }
}

/// People's short profiles by MRI, as Teams resolves people it only knows
/// by MRI (`POST {mt}/beta/users/fetchShortProfile` with the MRIs; the
/// reply's `value` lists `{mri, displayName, userPrincipalName, ...}`).
/// Unknown MRIs are left out.
pub async fn short_profile_records(
    client: &TeamsClient,
    mris: &[String],
) -> Result<Vec<serde_json::Value>> {
    if client.is_personal() {
        return personal_profile_records(client, mris).await;
    }
    let (consumers, mris): (Vec<&String>, Vec<&String>) = mris
        .iter()
        .filter(|m| m.starts_with("8:"))
        .partition(|m| crate::identity::is_consumer_mri(m));
    // Teams free people (8:live:…): fetchShortProfile doesn't know them;
    // Teams' work client asks fetchTflProfiles.
    let mut out = if consumers.is_empty() {
        Vec::new()
    } else {
        let consumers: Vec<String> = consumers.into_iter().cloned().collect();
        tfl_profiles(client, &consumers).await.unwrap_or_else(|e| {
            tracing::debug!("Teams free profiles unavailable: {e:#}");
            Vec::new()
        })
    };
    if mris.is_empty() {
        return Ok(out);
    }
    let (base, token) = super::tabs::middle_tier(client).await?;
    let req = client
        .http()
        .post(format!("{base}/beta/users/fetchShortProfile?isMailAddress=false&enableGuest=true&skypeTeamsInfo=true"));
    let v: serde_json::Value = client
        .middle_tier_auth(req, &token)
        .json(&mris)
        .send()
        .await?
        .error_for_status()
        .context("Short profiles")?
        .json_capped()
        .await?;
    out.extend(
        v["value"]
            .as_array()
            .into_iter()
            .flatten()
            .cloned()
            .map(with_listed_email),
    );
    Ok(out)
}

/// People's short profiles as a personal account's client (Teams free)
/// reads them from its own middle tier: Teams free people with `POST
/// {mt}/beta/users/fetchShortProfile?…&ggEnabled=true` (`type` "`TFLUser`"; it answers an
/// empty name for a work user), and work users (`8:orgid:`) with `POST
/// {mt}/beta/users/fetchFederated` (`type` "Federated", with their
/// `email` and `tenantName`). Both with the bearer and Skype token
/// (captured 2026-11-28). Records without a name are left out.
async fn personal_profile_records(
    client: &TeamsClient,
    mris: &[String],
) -> Result<Vec<serde_json::Value>> {
    let (work, consumers): (Vec<&String>, Vec<&String>) = mris
        .iter()
        .filter(|m| crate::identity::is_person_mri(m))
        .partition(|m| crate::identity::work_object_id(m).is_some());
    let (base, token) = super::tabs::middle_tier(client).await?;
    let mut out = Vec::new();
    for (path, list) in [
        (
            // (Teams free's whole query: without ggEnabled the middle
            // tier leaves out people who aren't your contacts yet, such as
            // whoever sent you a request; live check 2026-11-28.)
            "fetchShortProfile?isMailAddress=false&enableGuest=true&skypeTeamsInfo=true&canBeSmtpAddress=false&includeIBBarredUsers=false&includeDisabledAccounts=false&ggEnabled=true",
            consumers,
        ),
        ("fetchFederated", work),
    ] {
        if list.is_empty() {
            continue;
        }
        let req = client
            .http()
            .post(format!("{base}/beta/users/{path}"))
            .header("x-ms-client-type", "cdlworker");
        let v: serde_json::Value = client
            .middle_tier_auth(req, &token)
            .json(&list)
            .send()
            .await?
            .error_for_status()
            .context("Short profiles")?
            .json_capped()
            .await?;
        out.extend(
            v["value"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| {
                    p["displayName"]
                        .as_str()
                        .is_some_and(|n| !n.trim().is_empty())
                })
                .cloned()
                .map(with_listed_email),
        );
    }
    Ok(out)
}

/// A short profile with its `email` from `emailsInfo` when it has none:
/// Teams free's middle tier lists a person's addresses only there
/// (`"emailsInfo":[{"address":…}]`, and `"visibility":"Private"` for one
/// they don't share), and its `userPrincipalName` is their Skype ID, not
/// an address.
pub fn with_listed_email(mut p: serde_json::Value) -> serde_json::Value {
    if p["email"].as_str().is_none_or(str::is_empty)
        && let Some(e) = p["emailsInfo"].as_array().and_then(|l| l.first()).cloned()
        && let Some(a) = e["address"].as_str().filter(|a| a.contains('@'))
    {
        p["email"] = a.into();
        p["emailPrivate"] = e["visibility"]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case("Private"))
            .into();
    }
    p
}

/// Teams free people's profiles as a work account sees them, in
/// fetchShortProfile's shape (`{mri, displayName, email, type}`): Teams'
/// work client resolves `8:live:` members with `POST {mt}/beta/users/
/// fetchTflProfiles?edEnabled=false&includeDisabledAccounts=true` and
/// `{"mris": […]}`; the reply's `resolvedUsers` are `type` "`TflConsumer`"
/// with their `displayName`, `skypeId` and `emailsInfo` (an address only
/// when they share it). Remembered for an hour, so every chat, roster and
/// name lookup doesn't ask again.
pub async fn tfl_profiles(client: &TeamsClient, mris: &[String]) -> Result<Vec<serde_json::Value>> {
    use std::time::{Duration, Instant};
    const TTL: Duration = Duration::from_secs(3600);
    let mut out = Vec::new();
    let mut want = Vec::new();
    {
        let cache = TFL_PROFILES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for m in mris {
            let key = m.to_ascii_lowercase();
            match cache
                .as_ref()
                .and_then(|c| c.get(&key))
                .filter(|(at, _)| at.elapsed() < TTL)
            {
                Some((_, p)) => out.push(p.clone()),
                None if !want.contains(m) => want.push(m.clone()),
                None => {}
            }
        }
    }
    if want.is_empty() {
        return Ok(out);
    }
    let (base, token) = super::tabs::middle_tier(client).await?;
    let v: serde_json::Value = client
        .http()
        .post(format!(
            "{base}/beta/users/fetchTflProfiles?edEnabled=false&includeDisabledAccounts=true"
        ))
        .bearer_auth(&token)
        .header("x-ms-client-caller", "chatList")
        .json(&serde_json::json!({ "mris": want }))
        .send()
        .await?
        .error_for_status()
        .context("Teams free profiles")?
        .json_capped()
        .await?;
    let found: Vec<serde_json::Value> = v["resolvedUsers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(tfl_profile_record)
        .collect();
    let mut cache = TFL_PROFILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let cache = cache.get_or_insert_with(Default::default);
    for p in &found {
        if let Some(m) = p["mri"].as_str() {
            cache.insert(m.to_ascii_lowercase(), (Instant::now(), p.clone()));
        }
    }
    out.extend(found);
    Ok(out)
}

/// The Teams free person who started chat `thread`, with the address
/// Teams' work client gets for them there: `fetchTflProfiles` with
/// `{"invitersToThreads": {mri: thread}}` (the plain `mris` form gives
/// `emailsInfo: []` for someone who doesn't share their address; this one
/// gives it, marked "Private"; live check 2026-11-27). Remembered for an
/// hour per person and chat.
pub async fn tfl_inviter(
    client: &TeamsClient,
    mri: &str,
    thread: &str,
) -> Option<serde_json::Value> {
    use std::time::{Duration, Instant};
    if !crate::identity::is_consumer_mri(mri) || !thread.starts_with("19:") {
        return None;
    }
    let key = format!("{}|{thread}", mri.to_ascii_lowercase());
    if let Some((_, v)) = TFL_INVITERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .and_then(|c| c.get(&key))
        .filter(|(at, _)| at.elapsed() < Duration::from_secs(3600))
    {
        return v.clone();
    }
    let found =
        async {
            let (base, token) = super::tabs::middle_tier(client).await?;
            let v: serde_json::Value = client
            .http()
            .post(format!(
                "{base}/beta/users/fetchTflProfiles?edEnabled=false&includeDisabledAccounts=true"
            ))
            .bearer_auth(&token)
            .header("x-ms-client-caller", "chatRequest")
            .json(&{
                let mut inviters = serde_json::Map::new();
                inviters.insert(mri.to_string(), serde_json::Value::String(thread.to_string()));
                serde_json::json!({ "invitersToThreads": inviters })
            })
            .send()
            .await?
            .error_for_status()?
            .json_capped()
            .await?;
            anyhow::Ok(
                v["resolvedUsers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(tfl_profile_record)
                    .find(|p| {
                        p["mri"]
                            .as_str()
                            .is_some_and(|m| m.eq_ignore_ascii_case(mri))
                    }),
            )
        }
        .await
        .unwrap_or_else(|e| {
            tracing::debug!("Teams free inviter: {e:#}");
            None
        });
    TFL_INVITERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(Default::default)
        .insert(key, (Instant::now(), found.clone()));
    found
}

/// One of fetchTflProfiles' `resolvedUsers` in fetchShortProfile's shape
/// (`{mri, displayName, email, emailPrivate, type}`). The address is the
/// first one they share (`emailsInfo` `{address, visibility}`), else the
/// first one given, then marked private (visibility "Private").
pub fn tfl_profile_record(u: &serde_json::Value) -> Option<serde_json::Value> {
    let s = |k: &str| u[k].as_str().unwrap_or_default().trim().to_string();
    let mri = Some(s("mri"))
        .filter(|m| crate::identity::is_consumer_mri(m))
        .or_else(|| {
            Some(s("skypeId"))
                .filter(|id| !id.is_empty())
                .map(|id| crate::identity::user_mri(&id))
                .filter(|m| crate::identity::is_consumer_mri(m))
        })?;
    let emails: Vec<&serde_json::Value> = u["emailsInfo"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["address"].as_str().is_some_and(|a| a.contains('@')))
        .collect();
    let private = |e: &serde_json::Value| {
        e["visibility"]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case("private"))
    };
    let pick = emails.iter().find(|e| !private(e)).or(emails.first());
    let email = pick
        .and_then(|e| e["address"].as_str())
        .unwrap_or_default()
        .to_string();
    Some(serde_json::json!({
        "mri": mri,
        "displayName": s("displayName"),
        "email": email,
        "emailPrivate": pick.is_some_and(|e| private(e)),
        "type": "TflConsumer",
        "userType": "TflConsumer",
    }))
}

/// The short name Teams uses for someone in a group chat's notification
/// ("OST: hello" for Test 2; Teams' 99234 `ob`): the given name when
/// the display name starts with it (and not with the surname); the display
/// name up to any "(" when it starts with the surname instead; in Japanese
/// the surname; otherwise the display name.
pub fn short_name(locale: &str, surname: &str, given: &str, display: &str) -> String {
    let before_paren = |s: &str| {
        s.split(['(', '\u{FF08}'])
            .next()
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let starts_given = !given.is_empty() && display.starts_with(given);
    let starts_surname = !surname.is_empty() && display.starts_with(surname);
    let name = if !surname.is_empty() && locale.eq_ignore_ascii_case("ja-jp") {
        before_paren(surname)
    } else if starts_given && !starts_surname {
        given.to_string()
    } else if starts_surname && !starts_given {
        before_paren(display)
    } else {
        String::new()
    };
    if name.is_empty() {
        display.to_string()
    } else {
        name
    }
}

/// People's display names by MRI (`short_profile_records`' `displayName`).
pub async fn short_profiles(
    client: &TeamsClient,
    mris: &[String],
) -> Result<Vec<(String, String)>> {
    Ok(short_profile_records(client, mris)
        .await?
        .iter()
        .filter_map(|p| {
            let mri = p["mri"].as_str()?.to_string();
            let name = p["displayName"]
                .as_str()
                .filter(|n| !n.is_empty())?
                .to_string();
            Some((mri, name))
        })
        .collect())
}

#[cfg(test)]
#[path = "directory_net_tests.rs"]
mod net_tests;

#[cfg(test)]
#[path = "directory_phone_tests.rs"]
mod phone_tests;
