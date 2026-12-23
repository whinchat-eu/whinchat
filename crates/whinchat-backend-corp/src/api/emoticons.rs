// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Teams' emoticons (personal expressions): the catalogue Teams downloads
//! from its CDN, and the images it draws reactions and emoji with.
//!
//! From the client code (async-entry 401251 `C`/`W`, 446619 sizes, 983508
//! base URL; metadata loader `loadEmoticonResourcesFromCDN`):
//! - metadata: `{statics}/evergreen-assets/personal-expressions/v1/metadata/{emoticonAssetVersion}/{locale}.json`;
//! - image: `{base}/{id}/default/{size}[_anim]_f[_s{tone+1}].png?v={etag}`.

use crate::instance::Scoped;
use crate::net::Capped as _;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Teams' statics host and the emoticon paths under it.
pub const STATICS: &str = "https://teams.public.onecdn.static.microsoft";
pub const ASSET_PATH: &str = "/evergreen-assets/personal-expressions/v2/assets/emoticons";
pub const METADATA_PATH: &str = "/evergreen-assets/personal-expressions/v1/metadata/";
/// The live `emoticonAssetVersion` (Messaging settings).
pub const ASSET_VERSION: &str = "ec4576179210cde40ce5494513213583";
/// Skin tones run 0 (none) to 5 (401251 `u`).
pub const MAX_TONE: u8 = 5;

/// One emoticon from the metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Emoticon {
    pub id: String,
    pub description: String,
    #[serde(default)]
    pub shortcuts: Vec<String>,
    #[serde(default)]
    pub unicode: String,
    /// The image version (`?v=`).
    #[serde(default)]
    pub etag: String,
    /// Has skin tones.
    #[serde(default)]
    pub diverse: bool,
    #[serde(default)]
    pub keywords: Vec<String>,
}

/// A picker category.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub title: String,
    pub emoticons: Vec<Emoticon>,
}

#[derive(Debug, Deserialize)]
struct Metadata {
    categories: Vec<Category>,
}

/// The catalogue: categories in Teams' order, and every emoticon by id.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub categories: Vec<Category>,
    by_id: HashMap<String, Emoticon>,
}

impl Catalog {
    pub fn from_json(json: &[u8]) -> Result<Self> {
        let m: Metadata = serde_json::from_slice(json).context("emoticon metadata")?;
        let by_id = m
            .categories
            .iter()
            .flat_map(|c| c.emoticons.iter())
            .map(|e| (e.id.clone(), e.clone()))
            .collect();
        Ok(Self {
            categories: m.categories,
            by_id,
        })
    }

    pub fn get(&self, id: &str) -> Option<&Emoticon> {
        self.by_id.get(id)
    }

    /// A reaction's name as Teams shows it: the six classic ones by name,
    /// otherwise the emoticon's description (226455); the six in the app
    /// language (`icons_${id}_reactions`).
    pub fn reaction_name(&self, key: &str) -> String {
        use crate::i18n::tr_id;
        let (id, _) = parse_key(key);
        match id.as_str() {
            "like" | "yes" => tr_id("Like", "messaging:k4e5xa0ih"),
            "heart" => tr_id("Heart", "messaging:kaxpfkm2m"),
            "laugh" => tr_id("Laugh", "messaging:kbg81yub9"),
            "surprised" => tr_id("Surprised", "messaging:k7tq6d4o3"),
            "sad" => tr_id("Sad", "messaging:kbhybxwjq"),
            "angry" => tr_id("Angry", "messaging:k27xecwgd"),
            _ => self.get(&id).map(|e| e.description.clone()).unwrap_or(id),
        }
    }

    /// The emoji character for a key (for text and accessibility).
    pub fn unicode(&self, key: &str) -> String {
        let (id, _) = parse_key(key);
        self.get(asset_id(&id))
            .or_else(|| self.get(&id))
            .map_or_default(|e| e.unicode.clone())
    }

    /// The image URL for a key at `size` (one of Teams' asset sizes).
    pub fn image_url(&self, key: &str, size: u32, animated: bool) -> Option<String> {
        let (id, tone) = parse_key(key);
        let asset = asset_id(&id);
        let e = self.get(asset).or_else(|| self.get(&id))?;
        let tone = if tone > 0 {
            format!("_s{}", tone + 1)
        } else {
            String::new()
        };
        let anim = if animated { "_anim" } else { "" };
        let v = if e.etag.is_empty() {
            String::new()
        } else {
            format!("?v={}", e.etag)
        };
        Some(format!(
            "{STATICS}{ASSET_PATH}/{asset}/default/{size}{anim}_f{tone}.png{v}"
        ))
    }
}

/// Teams' quick reactions when the user has none set
/// (`defaultMessageReactions`, live and code default).
pub const DEFAULT_QUICK_REACTIONS: [&str; 4] = ["like", "heart", "laugh", "surprised"];

/// Teams' Recent emoticons before the user has any
/// (`recentReactions.defaultReactions`, live).
pub const DEFAULT_RECENT_REACTIONS: [&str; 36] = [
    "surprised",
    "cry",
    "angry",
    "hearteyes",
    "cool",
    "handsinair",
    "fistbump",
    "fire",
    "1f389_partypopper",
    "1f440_eyes",
    "1f4af_hundredpointssymbol",
    "1f4a1_electriclightbulb",
    "2714_heavycheckmark",
    "2795_heavyplussign",
    "2716_heavymultiplicationx",
    "1f51c_soon",
    "1f6a2_ship",
    "think",
    "1f97a_pleadingface",
    "loudlycrying",
    "giggle",
    "relieved",
    "whew",
    "1f4ce_paperclip",
    "upsidedownface",
    "smilingfacewithtear",
    "screamingfear",
    "speechless",
    "blankface",
    "stareyes",
    "1f92a_zanyface",
    "unamused",
    "party",
    "rofl",
    "highfive",
    "rock",
];

/// The Recent list after reacting with `key`: it moves to the front, and the
/// list keeps Teams' length.
pub fn note_recent(list: &[String], key: &str) -> Vec<String> {
    let (id, _) = parse_key(key);
    let mut out = vec![id.clone()];
    out.extend(list.iter().filter(|k| **k != id).cloned());
    out.truncate(DEFAULT_RECENT_REACTIONS.len());
    out
}

/// Roam the Recent list, as Teams writes it.
pub async fn set_recent_reactions(
    client: &super::client::TeamsClient,
    list: &[String],
) -> Result<()> {
    let url = format!(
        "{}/v1/users/ME/properties?name=recentReactions",
        client.chat_service_url()
    );
    client
        .chat_request(
            reqwest::Method::PUT,
            &url,
            &serde_json::json!({ "recentReactions": serde_json::to_string(list)? }),
        )
        .await?;
    Ok(())
}

/// Save the quick reactions (Teams' Customize: `updateUserPreferences`
/// category `defaultMessageReactions`, a JSON string of service keys).
pub async fn set_default_reactions(
    client: &super::client::TeamsClient,
    client_ids: &[String],
) -> Result<()> {
    let keys: Vec<&str> = client_ids.iter().map(|k| server_key(k)).collect();
    let url = format!(
        "{}/v1/users/ME/properties?name=defaultMessageReactions",
        client.chat_service_url()
    );
    client
        .chat_request(
            reqwest::Method::PUT,
            &url,
            &serde_json::json!({ "defaultMessageReactions": serde_json::to_string(&keys)? }),
        )
        .await?;
    Ok(())
}

/// Save the preferred skin tone (category `preferredSkinToneIndex`, sent as
/// a string).
pub async fn set_skin_tone(client: &super::client::TeamsClient, tone: u8) -> Result<()> {
    let url = format!(
        "{}/v1/users/ME/properties?name=preferredSkinToneIndex",
        client.chat_service_url()
    );
    client
        .chat_request(
            reqwest::Method::PUT,
            &url,
            &serde_json::json!({ "preferredSkinToneIndex": tone.min(MAX_TONE).to_string() }),
        )
        .await?;
    Ok(())
}

/// A reaction key's emoticon and skin tone: `like-tone2` → (`like`, 2)
/// (401251 `W`).
pub fn parse_key(key: &str) -> (String, u8) {
    if key.len() <= 40
        && let Some((id, tone)) = key.rsplit_once("-tone")
        && !id.is_empty()
        && !id.contains(char::is_whitespace)
        && let Ok(t) = tone.parse::<u8>()
    {
        return (id.to_string(), t.min(MAX_TONE));
    }
    (key.to_string(), 0)
}

/// The server's `like` is drawn with the `yes` asset.
/// Emoticon ids are Teams' client ids; the service keys three of them
/// differently (77708): its `like` is the client's `yes`, and the client's
/// `like` and `star` are `likeWithFaceMSER` and `starMSER` there.
fn asset_id(id: &str) -> &str {
    id
}

/// The client id of a service reaction key (77708 `$`).
pub fn client_key(key: &str) -> &str {
    match key {
        "like" => "yes",
        "likeWithFaceMSER" => "like",
        "starMSER" => "star",
        k => k,
    }
}

/// The service key of a client reaction id (77708 `a`).
pub fn server_key(key: &str) -> &str {
    match key {
        "like" => "likeWithFaceMSER",
        "star" => "starMSER",
        "yes" => "like",
        k => k,
    }
}

/// An emoticon in the user's preferred skin tone: `{id}-tone{n}` for one
/// with skin tones when a tone is set (Teams' `NM`).
pub fn with_tone(catalog: Option<&Catalog>, id: &str, tone: u8) -> String {
    let (base, _) = parse_key(id);
    let diverse = catalog
        .and_then(|c| c.get(&base))
        .is_some_and(|e| e.diverse);
    if diverse && tone > 0 {
        format!("{base}-tone{}", tone.min(MAX_TONE))
    } else {
        id.to_string()
    }
}

/// The quick reactions as the hover bar shows them: with a skin tone set,
/// Like becomes `yes-tone{n}` (547607 `x`); then the client ids.
pub fn quick_with_tone(list: &[String], tone: u8) -> Vec<String> {
    list.iter()
        .map(|k| {
            if tone > 0 && k == "like" {
                format!("yes-tone{}", tone.min(MAX_TONE))
            } else {
                client_key(k).to_string()
            }
        })
        .collect()
}

/// The user's reaction settings, from the roamed user properties: Recent,
/// the quick reactions and the preferred skin tone (0 for none).
pub struct ReactionPrefs {
    pub recent: Vec<String>,
    pub quick: Vec<String>,
    pub tone: u8,
}

impl ReactionPrefs {
    /// From the user properties object (`/v1/users/ME/properties`).
    pub fn from_properties(v: &serde_json::Value) -> Self {
        let list = |name: &str| {
            v.get(name)
                .and_then(|r| r.as_str())
                .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                .filter(|l| !l.is_empty())
        };
        let owned = |l: &[&str]| {
            l.iter()
                .map(std::string::ToString::to_string)
                .collect::<Vec<_>>()
        };
        let tone = v
            .get("preferredSkinToneIndex")
            .and_then(|t| t.as_u64().or_else(|| t.as_str()?.trim().parse().ok()))
            .filter(|t| *t <= u64::from(MAX_TONE))
            .unwrap_or(0) as u8;
        let quick =
            list("defaultMessageReactions").unwrap_or_else(|| owned(&DEFAULT_QUICK_REACTIONS));
        Self {
            recent: list("recentReactions").unwrap_or_else(|| owned(&DEFAULT_RECENT_REACTIONS)),
            quick: quick_with_tone(&quick, tone),
            tone,
        }
    }
}

/// The user's reaction settings, or Teams' defaults when unreadable.
pub async fn reaction_prefs(client: &super::client::TeamsClient) -> ReactionPrefs {
    let url = format!("{}/v1/users/ME/properties", client.chat_service_url());
    let v = match client.chat_get(&url).await {
        Ok(r) => r
            .json_capped::<serde_json::Value>()
            .await
            .unwrap_or_default(),
        Err(_) => serde_json::Value::Null,
    };
    ReactionPrefs::from_properties(&v)
}

/// Teams' named emoticon sizes and their asset sizes, normal and hi-DPI
/// (401251 `b`, 446619): the hover bar's reactions are "medium".
pub fn asset_size(named: &str, hidpi: bool) -> u32 {
    match (named, hidpi) {
        ("extra-large", _) => 100,
        ("large", false) => 50,
        ("large", true) => 100,
        ("medium", false) => 30,
        ("medium", true) => 60,
        ("medium-large", false) => 40,
        ("medium-large", true) => 100,
        ("extra-small", false) => 16,
        ("extra-small", true) => 20,
        (_, false) => 20,
        (_, true) => 50,
    }
}

/// The catalogue, downloaded once and kept in `cache_dir`.
pub async fn load_catalog(cache_dir: &Path, locale: &str) -> Result<Catalog> {
    let file = cache_dir.join(format!("emoticons-{ASSET_VERSION}-{locale}.json"));
    if let Ok(b) = std::fs::read(&file)
        && let Ok(c) = Catalog::from_json(&b)
    {
        return Ok(c);
    }
    let url = format!("{STATICS}{METADATA_PATH}{ASSET_VERSION}/{locale}.json");
    let bytes = tokio::time::timeout(
        REMOTE_IMAGE_TIMEOUT,
        fetch_anonymous(&url, REMOTE_IMAGE_MAX_BYTES),
    )
    .await
    .map_err(|_| anyhow::anyhow!("emoticon metadata took too long"))?
    .context("emoticon metadata")?;
    let catalog = Catalog::from_json(&bytes)?;
    crate::private_fs::write_private(&file, &bytes)?;
    Ok(catalog)
}

/// The most a remote card picture (or bot icon) may weigh. Teams' own
/// card pictures are well under it; a bigger answer is given up while it
/// streams, so a card can't make the app download or keep an arbitrary amount.
pub const REMOTE_IMAGE_MAX_BYTES: usize = 10 * 1024 * 1024;
/// How long fetching one remote picture may take in all.
pub const REMOTE_IMAGE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// The most a message's GIF or sticker may weigh. These play from the
/// disk cache (TASK-0575), where they used to load straight from the
/// network, held in memory, with no limit; Giphy's GIFs in Teams' picker
/// are a few MB.
pub const FUN_MEDIA_MAX_BYTES: usize = 40 * 1024 * 1024;
/// How long fetching one GIF or sticker may take in all.
pub const FUN_MEDIA_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
/// The most the GIFs and stickers kept on disk (`fun-media`) may take: the
/// oldest not on screen go to make room for a new one. The cache sweeper
/// leaves this folder alone, since a GIF on screen reopens its file.
pub const FUN_MEDIA_DISK_CAP: u64 = 200 * 1024 * 1024;
/// GIFs and stickers downloaded at the same time, at most.
const FUN_MEDIA_PARALLEL: usize = 2;
/// What `fun-media` is trimmed to before a download: room for every
/// download that may run at the same time, so the folder stays within
/// [`FUN_MEDIA_DISK_CAP`] while they all finish (Codex on #275).
const FUN_MEDIA_ROOM_BUDGET: u64 =
    FUN_MEDIA_DISK_CAP - (FUN_MEDIA_PARALLEL * FUN_MEDIA_MAX_BYTES) as u64;
const _: () = assert!(FUN_MEDIA_DISK_CAP >= (FUN_MEDIA_PARALLEL * FUN_MEDIA_MAX_BYTES) as u64);

/// Whether a picture comes from where a message's GIFs and stickers do:
/// Giphy's media hosts or Teams' static content, over https, with no user
/// info or port. Only [`fun_media_file`] fetches with the larger limits,
/// and only from these.
pub fn fun_media_host(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.username().is_empty()
            && u.password().is_none()
            && u.port().is_none()
            && matches!(u.host(), Some(url::Host::Domain(h))
                if (h.starts_with("media") && h.ends_with(".giphy.com"))
                    || h == "teams.public.onecdn.static.microsoft")
    })
}

/// The raster formats a remote picture may be in, by their magic bytes,
/// with the extension the cached file gets (the UI toolkit picks its decoder by it).
fn raster_kind(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(b"BM") {
        Some("bmp")
    } else {
        None
    }
}

/// Whether bytes are a picture in one of the raster formats the app shows
/// (PNG, JPEG, GIF, WebP, BMP): never an SVG or another document the UI toolkit's
/// loaders would parse.
pub fn is_raster(bytes: &[u8]) -> bool {
    raster_kind(bytes).is_some()
}

/// Whether base64 text (standard or URL-safe alphabet, whitespace
/// skipped) starts with a raster picture's magic bytes ([`is_raster`]):
/// what a `data:` picture holds, whatever type it declares, since the UI toolkit's
/// image reader goes by the bytes (an SVG declared as PNG is still read as
/// an SVG). Only the first 24 characters are decoded.
pub fn base64_raster(text: &str) -> bool {
    let mut bytes = Vec::with_capacity(18);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes().filter(|b| !b.is_ascii_whitespace()).take(24) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            // Padding, or anything else, ends the data.
            _ => break,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    is_raster(&bytes)
}

/// Every extension [`raster_kind`] gives, plus `svg` for icons that may be.
const CACHED_EXTS: &[&str] = &["png", "jpg", "gif", "webp", "bmp", "svg"];

/// Whether a card's `data:` picture may be shown: a base64 raster image
/// (PNG, JPEG, GIF, WebP or BMP), by its declared type and by its bytes
/// ([`base64_raster`]), no bigger than a remote one may be. An SVG (which
/// the UI toolkit renders with its own loader), even one declared as PNG, or any other
/// type is refused.
pub fn raster_data_url(url: &str) -> bool {
    let Some(rest) = url
        .get(..5)
        .filter(|p| p.eq_ignore_ascii_case("data:"))
        .map(|_| &url[5..])
    else {
        return false;
    };
    let Some((meta, data)) = rest.split_once(',') else {
        return false;
    };
    let meta = meta.to_ascii_lowercase();
    let Some(mime) = meta.strip_suffix(";base64") else {
        return false;
    };
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" | "image/bmp"
    ) && data.len() <= REMOTE_IMAGE_MAX_BYTES / 3 * 4
        && data
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_'))
        && base64_raster(data)
}

/// A card's remote image on disk (Teams fetches these through its URL
/// proxy), downloading it the first time; named by a hash of its URL and
/// the format its bytes are in. Only raster pictures are kept (an SVG is
/// refused unless `svg`, for icons from Microsoft's app catalog, or it comes from
/// Microsoft's static content, see [`microsoft_static`]), and the
/// download gives up past [`REMOTE_IMAGE_MAX_BYTES`] or
/// [`REMOTE_IMAGE_TIMEOUT`].
pub async fn remote_image_file(
    url: &str,
    cache_dir: &Path,
    client: Option<&super::client::TeamsClient>,
    svg: bool,
) -> Result<PathBuf> {
    picture_file(
        url,
        "card-images",
        cache_dir,
        client,
        svg,
        REMOTE_IMAGE_MAX_BYTES,
        REMOTE_IMAGE_TIMEOUT,
    )
    .await
}

/// The copy of `url` that [`remote_image_file`] kept already, without
/// fetching anything: a few file lookups, cheap enough for the GUI thread,
/// so a picture kept by an earlier run shows at once (TASK-0583).
pub fn kept_remote_image(url: &str, cache_dir: &Path, svg: bool) -> Option<PathBuf> {
    kept_picture(
        &picture_base(cache_dir, "card-images", url),
        svg || microsoft_static(url),
    )
}

/// A message's GIF or sticker on disk, downloading it the first time, as
/// [`remote_image_file`] but up to [`FUN_MEDIA_MAX_BYTES`] and
/// [`FUN_MEDIA_TIMEOUT`], kept apart from card pictures (Codex on #275: a
/// card naming a Giphy address keeps the card limits). Only from
/// [`fun_media_host`]s, without credentials; at most
/// [`FUN_MEDIA_PARALLEL`] at a time, and the folder stays within
/// [`FUN_MEDIA_DISK_CAP`] (the oldest files go first).
pub async fn fun_media_file(url: &str, cache_dir: &Path) -> Result<PathBuf> {
    static SLOTS: Scoped<tokio::sync::Semaphore> =
        Scoped::new(|| tokio::sync::Semaphore::const_new(FUN_MEDIA_PARALLEL));
    anyhow::ensure!(fun_media_host(url), "Not a GIF or sticker address");
    let folder = fun_media_folder();
    let base = picture_base(cache_dir, &folder, url);
    if let Some(p) = kept_picture(&base, false) {
        return Ok(p);
    }
    let _slot = SLOTS.acquire().await?;
    if let Some(p) = kept_picture(&base, false) {
        return Ok(p);
    }
    // (A kept connection to the GIF host was checked when it was opened, so
    // the switch is asked here too.)
    anyhow::ensure!(
        crate::security::Guard::current()
            .feature_allowed(whinchat_protocol::privacy::feature::GIFS),
        "GIFs are switched off"
    );
    // GIFs on screen keep their files: QMovie opens the file again each
    // time a GIF starts over (Codex on #275).
    let keep: std::collections::HashSet<std::ffi::OsString> = pinned_fun_media()
        .iter()
        .filter_map(|u| {
            picture_base(cache_dir, &folder, u)
                .file_name()
                .map(std::borrow::ToOwned::to_owned)
        })
        .collect();
    if !make_room(&cache_dir.join(&folder), FUN_MEDIA_ROOM_BUDGET, &keep) {
        FUN_WAITING.store(true, std::sync::atomic::Ordering::Release);
        return Err(anyhow::Error::new(FunMediaNoRoom));
    }
    picture_file(
        url,
        &folder,
        cache_dir,
        None,
        false,
        FUN_MEDIA_MAX_BYTES,
        FUN_MEDIA_TIMEOUT,
    )
    .await
}

/// The cache folder a message's GIFs and stickers are kept in: one per
/// account profile (`fun-media`, `fun-media-<WHINCHAT_PROFILE>`), since each
/// account's process knows only its own GIFs on screen (Codex on #275).
pub fn fun_media_folder() -> String {
    match crate::config::profile() {
        Some(p) => format!("{FUN_MEDIA_DIR}-{p}"),
        None => FUN_MEDIA_DIR.to_string(),
    }
}

/// The first account's GIF folder (another profile's adds `-<profile>`).
pub const FUN_MEDIA_DIR: &str = "fun-media";

/// How old a temporary file in the GIF folder must be before making room
/// may delete it: well past a download's [`FUN_MEDIA_TIMEOUT`].
const STALE_TEMP: std::time::Duration = std::time::Duration::from_secs(600);

/// Remove this profile's GIF and sticker folder from the cache
/// (`cache_dir`): it goes with the account at sign-out, as the profile's
/// other kept data does (release candidate 2 M-3). Another profile's
/// folder stays.
pub fn forget_fun_media(cache_dir: &Path) {
    let dir = cache_dir.join(fun_media_folder());
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("couldn't remove the GIF cache: {e}"),
    }
}

/// A GIF or sticker wasn't downloaded because the ones on screen fill the
/// GIF folder. Nothing failed: it is asked for again once one goes
/// ([`take_fun_media_waiting`]).
#[derive(Debug)]
pub struct FunMediaNoRoom;

impl std::fmt::Display for FunMediaNoRoom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("No room for another GIF: the ones on screen fill the GIF cache")
    }
}

impl std::error::Error for FunMediaNoRoom {}

/// A GIF or sticker is waiting for room (see [`FunMediaNoRoom`]).
static FUN_WAITING: Scoped<std::sync::atomic::AtomicBool> =
    Scoped::new(|| std::sync::atomic::AtomicBool::new(false));

/// Whether a GIF or sticker was waiting for room (and no longer counts as
/// waiting): the caller asks for the pictures again.
pub fn take_fun_media_waiting() -> bool {
    FUN_WAITING.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// GIFs and stickers on screen, by address, with how many places show
/// each: their files are never deleted to make room.
static FUN_PINNED: Scoped<std::sync::Mutex<Option<HashMap<String, usize>>>> =
    Scoped::new(|| std::sync::Mutex::new(None));

/// A message's GIF or sticker starts (`on`) or stops showing somewhere.
pub fn pin_fun_media(url: &str, on: bool) {
    let mut g = FUN_PINNED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let m = g.get_or_insert_with(HashMap::new);
    if on {
        *m.entry(url.to_string()).or_insert(0) += 1;
    } else if let Some(n) = m.get_mut(url) {
        *n = n.saturating_sub(1);
        if *n == 0 {
            m.remove(url);
        }
    }
}

/// The addresses of the GIFs and stickers on screen.
fn pinned_fun_media() -> Vec<String> {
    let g = FUN_PINNED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    g.as_ref().map_or_default(|m| m.keys().cloned().collect())
}

/// Delete the oldest files in `dir` (by modification time), except those
/// whose stem is in `keep`, until what is left takes at most `budget`
/// bytes. False when the kept files alone don't leave that much. Another
/// download's temporary file (`private_fs::write_private`'s `.name…tmp`)
/// is never taken while it may still be written: only once it is older
/// than [`STALE_TEMP`] (left by a run that stopped).
fn make_room(
    dir: &Path,
    budget: u64,
    keep: &std::collections::HashSet<std::ffi::OsString>,
) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return true;
    };
    let now = std::time::SystemTime::now();
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok().filter(std::fs::Metadata::is_file)?;
            let modified = m.modified().ok()?;
            let temp = e.file_name().to_string_lossy().starts_with('.');
            if temp && now.duration_since(modified).unwrap_or_default() < STALE_TEMP {
                return None;
            }
            Some((modified, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, path) in files {
        if total <= budget {
            break;
        }
        if path.file_stem().is_some_and(|s| keep.contains(s)) {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
    total <= budget
}

/// Where a remote picture is kept: `folder` in the cache, named by a hash
/// of its address (the extension is the format's).
fn picture_base(cache_dir: &Path, folder: &str, url: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    cache_dir.join(folder).join(format!("{:016x}", h.finish()))
}

/// The kept copy at `base`, in any format (an SVG only when `svg_kept`).
fn kept_picture(base: &Path, svg_kept: bool) -> Option<PathBuf> {
    CACHED_EXTS
        .iter()
        .filter(|ext| svg_kept || **ext != "svg")
        .map(|ext| base.with_extension(ext))
        .find(|p| p.exists())
}

/// A remote picture on disk under `folder`, fetched up to `max` bytes
/// within `timeout` unless it is kept already.
async fn picture_file(
    url: &str,
    folder: &str,
    cache_dir: &Path,
    client: Option<&super::client::TeamsClient>,
    svg: bool,
    max: usize,
    timeout: std::time::Duration,
) -> Result<PathBuf> {
    // (A kept SVG was only kept when allowed: see below.)
    let svg_kept = svg || microsoft_static(url);
    let base = picture_base(cache_dir, folder, url);
    if let Some(p) = kept_picture(&base, svg_kept) {
        return Ok(p);
    }
    // The service rewrites card images to Teams' URL proxy
    // (`…asyncgw.teams.microsoft.com/urlp/v1/url/content?url=…`), which, like
    // the media store, wants the skype token. Only those exact services get
    // it (and only over https); any other picture is fetched without
    // credentials, and never over plain http.
    anyhow::ensure!(
        url::Url::parse(url).is_ok_and(|u| u.scheme() == "https"),
        "Card pictures load over https only"
    );
    let (bytes, landed) = fetch_limited(url, client, max, timeout).await?;
    let svg = svg_allowed(svg, url, landed.as_ref());
    let ext = picture_ext(&bytes, svg).with_context(|| {
        format!(
            "from {}",
            url::Url::parse(url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_default()
        )
    })?;
    let path = base.with_extension(ext);
    // Readable by its owner only (0600 in 0700 folders), like the app's other
    // private data, written whole through a fresh file of its own.
    if let Some(dir) = path.parent() {
        crate::private_fs::create_private_dir(dir)?;
    }
    crate::private_fs::write_private(&path, &bytes)?;
    Ok(path)
}

/// Whether a fetched picture may be an SVG: when the caller allows one
/// (Microsoft's app catalog), or when it came from Microsoft's static
/// content, judged on both the address asked for and the one the
/// download ended at after redirects (`landed`; None when unknown, which
/// allows none): a static host redirecting elsewhere gives no SVG.
fn svg_allowed(asked: bool, url: &str, landed: Option<&url::Url>) -> bool {
    asked || (microsoft_static(url) && landed.is_some_and(|u| microsoft_static(u.as_str())))
}

/// The extension a fetched picture is kept under: its raster format, or
/// `svg` for an SVG when `svg` allows one; anything else is refused.
fn picture_ext(bytes: &[u8], svg: bool) -> Result<&'static str> {
    match raster_kind(bytes) {
        Some(ext) => Ok(ext),
        None if svg && looks_like_svg(bytes) => Ok("svg"),
        None => anyhow::bail!("Not a picture that can be shown ({})", content_kind(bytes)),
    }
}

/// Whether a picture comes from Microsoft's own static content (Teams'
/// and Office's CDNs, Microsoft's sites), where Microsoft's cards keep
/// their SVG icons: https, a DNS name under `static.microsoft`,
/// `office.net` or `microsoft.com`. Not Teams' services under
/// `teams.microsoft.com` (its URL proxy relays any site's picture), and
/// not the hosts of people's own files (`SharePoint`, `OneDrive`, the media
/// store), which aren't on these domains.
fn microsoft_static(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else {
        return false;
    };
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() {
        return false;
    }
    let Some(url::Host::Domain(host)) = u.host() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    let under = |d: &str| host == d || host.strip_suffix(d).is_some_and(|rest| rest.ends_with('.'));
    (under("static.microsoft") || under("office.net") || under("microsoft.com"))
        && !under("teams.microsoft.com")
}

/// What a refused picture's bytes look like, for the log (never the bytes).
fn content_kind(bytes: &[u8]) -> &'static str {
    if bytes.is_empty() {
        "empty"
    } else if looks_like_svg(bytes) {
        "SVG"
    } else if bytes.trim_ascii_start().starts_with(b"<") {
        "markup"
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        "ISO media (AVIF/HEIC)"
    } else {
        "unknown"
    }
}

/// An SVG document (its `<svg` within the first KiB).
fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
    head.contains("<svg")
}

/// A picture's bytes: with the Skype token from Teams' own services, with
/// no credentials from anywhere else; up to `max` bytes and `timeout` in
/// all. With the address a third-party download ended at after redirects
/// (None from Teams' own services, which are never static content).
async fn fetch_limited(
    url: &str,
    client: Option<&super::client::TeamsClient>,
    max: usize,
    timeout: std::time::Duration,
) -> Result<(Vec<u8>, Option<url::Url>)> {
    let fetch = async {
        if crate::auth::token_hosts::allowed(url, crate::auth::token_hosts::Audience::Teams) {
            match client {
                Some(c) => Ok((c.ams_get_capped(url, max).await?, None)),
                None => anyhow::bail!("Not signed in"),
            }
        } else {
            let (bytes, landed) = fetch_anonymous_at(url, max).await?;
            Ok((bytes, Some(landed)))
        }
    };
    picture_within(timeout, fetch).await
}

/// `fetch`, given up after `timeout`.
async fn picture_within<T>(
    timeout: std::time::Duration,
    fetch: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(timeout, fetch)
        .await
        .map_err(|_| anyhow::anyhow!("The picture took too long"))?
}

/// A third-party picture's bytes, with no credentials, up to `max`: only
/// from a public https address.
async fn fetch_anonymous(url: &str, max: usize) -> Result<Vec<u8>> {
    Ok(fetch_anonymous_at(url, max).await?.0)
}

/// `fetch_anonymous`, with the address the download ended at.
async fn fetch_anonymous_at(url: &str, max: usize) -> Result<(Vec<u8>, url::Url)> {
    anyhow::ensure!(
        url::Url::parse(url).is_ok_and(|u| crate::net::public_https_url(&u)),
        "Not a public https address"
    );
    fetch_capped_at(&anonymous_client()?, url, max).await
}

/// `url`'s body through `http`, up to `max` (tests drive it directly).
#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
async fn fetch_capped(http: &reqwest::Client, url: &str, max: usize) -> Result<Vec<u8>> {
    Ok(fetch_capped_at(http, url, max).await?.0)
}

/// `fetch_capped`, with the address the answer came from (after
/// redirects).
async fn fetch_capped_at(
    http: &reqwest::Client,
    url: &str,
    max: usize,
) -> Result<(Vec<u8>, url::Url)> {
    let resp = http
        .get(url)
        .header(reqwest::header::USER_AGENT, "Mozilla/5.0")
        .send()
        .await?
        .error_for_status()?;
    let landed = resp.url().clone();
    // Teams' CDN keeps some pictures gzip-encoded (the meeting reactions'
    // sprite sheets come with `content-encoding: gzip` whatever was asked).
    let body = crate::net::read_capped_decoded(resp, max).await?;
    Ok((body, landed))
}

/// A client for third-party pictures: no cookies or credentials, TLS 1.2
/// or later, public addresses only (also after a redirect), and no
/// redirect to plain http. One for each instance, so its connections are
/// kept (TASK-0458).
fn anonymous_client() -> Result<reqwest::Client> {
    // A test's server answers this thread's requests, as it does the
    // shared clients' (crate::test_support).
    #[cfg(any(test, feature = "test-support"))]
    if let Some(c) = crate::auth::token_hosts::test_route::client(anonymous_builder()) {
        return Ok(c);
    }
    static CLIENT: Scoped<Option<reqwest::Client>> =
        Scoped::new(|| anonymous_builder().build().ok());
    CLIENT.clone().context("No client for pictures")
}

/// [`anonymous_client`]'s settings: public addresses only (by name and as
/// resolved), up to ten redirects that stay on public https addresses.
fn anonymous_builder() -> reqwest::ClientBuilder {
    // (The shared settings, with the guard that refuses hosts outside the
    // data sheet: a third-party address is not fetched.)
    crate::auth::token_hosts::shared_builder()
        .dns_resolver(std::sync::Arc::new(crate::net::PublicDns))
        .read_timeout(crate::auth::token_hosts::READ_TIMEOUT)
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() >= 10 {
                a.error("too many redirects")
            } else if crate::net::public_https_url(a.url()) {
                a.follow()
            } else {
                a.stop()
            }
        }))
}

/// An emoticon image on disk, downloading it the first time.
pub async fn image_file(url: &str, cache_dir: &Path) -> Result<PathBuf> {
    image_file_with(url, cache_dir, fetch_anonymous(url, REMOTE_IMAGE_MAX_BYTES)).await
}

/// [`image_file`], downloading it with `fetch` (run only when the file
/// isn't kept yet).
async fn image_file_with(
    url: &str,
    cache_dir: &Path,
    fetch: impl std::future::Future<Output = Result<Vec<u8>>>,
) -> Result<PathBuf> {
    let name: String = url
        .trim_start_matches(&format!("{STATICS}{ASSET_PATH}/"))
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    anyhow::ensure!(
        !name.is_empty() && name.chars().any(|c| c != '.'),
        "Not an emoticon address"
    );
    let path = cache_dir.join("emoticons").join(name);
    if path.exists() {
        return Ok(path);
    }
    let bytes = tokio::time::timeout(REMOTE_IMAGE_TIMEOUT, fetch)
        .await
        .map_err(|_| anyhow::anyhow!("The emoticon took too long"))??;
    if let Some(dir) = path.parent() {
        crate::private_fs::create_private_dir(dir)?;
    }
    crate::private_fs::write_private(&path, &bytes)?;
    Ok(path)
}

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod tests {
    use super::*;

    /// A picture kept by an earlier fetch is found without one, and an SVG
    /// only where the fetch would have kept it (TASK-0583).
    #[test]
    fn kept_remote_images_are_found_without_a_fetch() {
        let dir = std::env::temp_dir().join(format!("ost-kept-{}", std::process::id()));
        let app = "https://apps.example.com/icon.svg";
        let ms = "https://statics.teams.cdn.office.net/a/b.svg";
        let png = "https://pics.example.com/a.png";
        assert_eq!(kept_remote_image(png, &dir, false), None);
        std::fs::create_dir_all(dir.join("card-images")).unwrap();
        for (u, ext) in [(app, "svg"), (ms, "svg"), (png, "png")] {
            std::fs::write(
                picture_base(&dir, "card-images", u).with_extension(ext),
                b"x",
            )
            .unwrap();
        }
        assert_eq!(
            kept_remote_image(png, &dir, false),
            Some(picture_base(&dir, "card-images", png).with_extension("png"))
        );
        // A third party's SVG only for a caller that takes one (app icons).
        assert_eq!(kept_remote_image(app, &dir, false), None);
        assert!(kept_remote_image(app, &dir, true).is_some());
        // Microsoft's static content keeps its SVGs for everyone.
        assert!(kept_remote_image(ms, &dir, false).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only GIF and sticker hosts may use the media limits; card
    /// pictures, and hosts only made to look like those, never do (Codex
    /// on #275).
    #[test]
    fn only_gif_and_sticker_hosts_are_fun_media() {
        for u in [
            "https://media0.giphy.com/media/v1.x/abc/giphy.gif",
            "https://media.giphy.com/media/abc/giphy.gif",
            "https://teams.public.onecdn.static.microsoft/evergreen-assets/stickerassets/a/b.gif?v=5",
        ] {
            assert!(fun_media_host(u), "{u}");
        }
        for u in [
            "https://example.com/a.gif",
            "https://media0.giphy.com.example.com/a.gif",
            "https://giphy.com/a.gif",
            "http://media0.giphy.com/a.gif",
            "https://media0.giphy.com:8443/a.gif",
            "https://user@media0.giphy.com/a.gif",
            "https://us-prod.asyncgw.teams.microsoft.com/urlp/v1/url/content?url=x",
            "not a url",
        ] {
            assert!(!fun_media_host(u), "{u}");
        }
    }

    /// The GIF folder keeps within its budget, the oldest files going
    /// first (Codex security review on #275).
    #[test]
    fn the_fun_media_folder_drops_its_oldest_files_to_make_room() {
        let dir = std::env::temp_dir().join(format!("ost-fun-room-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let now = std::time::SystemTime::now();
        for (i, name) in ["a", "b", "c", "d"].iter().enumerate() {
            let p = dir.join(name);
            std::fs::write(&p, vec![0u8; 100]).unwrap();
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(now - std::time::Duration::from_secs(100 - i as u64 * 10))
                .unwrap();
        }
        let none = std::collections::HashSet::new();
        assert!(make_room(&dir, 250, &none));
        let left = |dir: &Path| {
            let mut v: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        assert_eq!(left(&dir), ["c", "d"]);
        assert!(make_room(&dir, 1000, &none));
        assert_eq!(left(&dir), ["c", "d"]);
        // A file on screen stays, though it is the oldest; when the kept
        // files alone are over the budget, there is no room.
        let keep: std::collections::HashSet<std::ffi::OsString> = ["c".into()].into();
        assert!(make_room(&dir, 100, &keep));
        assert_eq!(left(&dir), ["c"]);
        assert!(!make_room(&dir, 50, &keep));
        assert_eq!(left(&dir), ["c"]);
        // Another download's temporary file isn't taken while it may still
        // be written, however little room is asked for (release candidate
        // 2 M-2); one left long ago by a stopped run is.
        let writing = dir.join(".e.gif.1.x.tmp");
        let stale = dir.join(".f.gif.1.y.tmp");
        for p in [&writing, &stale] {
            std::fs::write(p, vec![0u8; 100]).unwrap();
        }
        std::fs::File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(now - STALE_TEMP - std::time::Duration::from_secs(1))
            .unwrap();
        assert!(make_room(&dir, 0, &none));
        assert_eq!(left(&dir), [".e.gif.1.x.tmp"]);
        std::fs::remove_dir_all(&dir).unwrap();
        // A missing folder is nothing to do.
        assert!(make_room(&dir, 0, &none));
    }

    /// Signing out removes this profile's GIF folder; another profile's
    /// stays.
    #[test]
    fn signing_out_removes_this_profiles_gif_folder() {
        let cache = std::env::temp_dir().join(format!("ost-fun-forget-{}", std::process::id()));
        let mine = cache.join(fun_media_folder());
        let other = cache.join(format!("{FUN_MEDIA_DIR}-someone-else"));
        for d in [&mine, &other] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("0123456789abcdef.gif"), b"GIF89a").unwrap();
        }
        forget_fun_media(&cache);
        assert!(!mine.exists());
        assert!(other.join("0123456789abcdef.gif").exists());
        // Nothing left to remove is fine.
        forget_fun_media(&cache);
        std::fs::remove_dir_all(&cache).unwrap();
    }

    /// Places showing a GIF pin it; it is unpinned when the last one goes.
    #[test]
    fn gifs_on_screen_are_pinned_until_the_last_place_goes() {
        let u = "https://media0.giphy.com/media/pin-test/giphy.gif";
        pin_fun_media(u, true);
        pin_fun_media(u, true);
        pin_fun_media(u, false);
        assert!(pinned_fun_media().iter().any(|p| p == u));
        pin_fun_media(u, false);
        assert!(!pinned_fun_media().iter().any(|p| p == u));
        // More releases than pins change nothing.
        pin_fun_media(u, false);
        assert!(!pinned_fun_media().iter().any(|p| p == u));
    }

    /// Each account profile keeps its GIFs in a folder of its own.
    #[test]
    fn each_profile_has_its_own_gif_folder() {
        // (Tests run without WHINCHAT_PROFILE, or with a valid one.)
        let f = fun_media_folder();
        match crate::config::profile() {
            Some(p) => assert_eq!(f, format!("fun-media-{p}")),
            None => assert_eq!(f, "fun-media"),
        }
        assert!(FunMediaNoRoom.to_string().contains("No room"));
    }

    /// Anything else is refused before any request.
    #[tokio::test]
    async fn fun_media_files_come_only_from_their_hosts() {
        let dir = std::env::temp_dir().join(format!("ost-fun-{}", std::process::id()));
        let e = fun_media_file("https://example.com/a.gif", &dir)
            .await
            .unwrap_err();
        assert!(
            e.to_string().contains("Not a GIF or sticker address"),
            "{e}"
        );
        assert!(!dir.exists());
    }

    fn catalog() -> Catalog {
        Catalog::from_json(
            br#"{"categories":[{"id":"c1","title":"Smilies","emoticons":[
                {"id":"yes","description":"Yes","unicode":"+1","etag":"v70","diverse":true},
                {"id":"like","description":"Like","unicode":"+1","etag":"v37","diverse":true},
                {"id":"heart","description":"Heart","unicode":"<3","etag":"v34"},
                {"id":"1f603_grinningfacewithbigeyes","description":"Grinning face with big eyes","etag":"v11"}]}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn only_raster_data_urls_pass() {
        for u in [
            "data:image/png;base64,iVBORw0KGgo=",
            "DATA:IMAGE/JPEG;BASE64,/9j/4AAQ",
            "data:image/gif;base64,R0lGODlh",
            "data:image/webp;base64,UklGRiQAAABXRUJQVlA4IA==",
            // (URL-safe base64.)
            "data:image/jpeg;base64,_9j_4P__",
        ] {
            assert!(raster_data_url(u), "{u}");
        }
        // The bytes count, not the declared type (release candidate 1 #4):
        // an SVG, a truncated header or text declared as a raster picture
        // is refused.
        for u in [
            "data:image/png;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciLz4=",
            "data:image/png;base64,iVBORw==",
            "data:image/webp;base64,UklGRg==",
            "data:image/gif;base64,PGh0bWw+",
        ] {
            assert!(!raster_data_url(u), "{u}");
        }
        assert!(base64_raster("iVBO Rw0K\nGgo="));
        assert!(!base64_raster(""));
        for u in [
            "data:image/svg+xml;base64,PHN2Zz4=",
            "data:image/svg+xml,<svg onload=x>",
            "data:text/html;base64,PGh0bWw+",
            "data:image/png,rawbytes",
            "data:image/png;base64,abc<def",
            "data:;base64,AAAA",
            "https://example.com/a.png",
            "",
        ] {
            assert!(!raster_data_url(u), "{u}");
        }
        let big = format!(
            "data:image/png;base64,{}",
            "A".repeat(REMOTE_IMAGE_MAX_BYTES / 3 * 4 + 4)
        );
        assert!(!raster_data_url(&big));
    }

    #[test]
    fn pictures_are_kept_by_their_bytes_not_their_name() {
        assert_eq!(picture_ext(b"\x89PNG\r\n\x1a\nrest", false).unwrap(), "png");
        assert_eq!(
            picture_ext(&[0xff, 0xd8, 0xff, 0xe0], false).unwrap(),
            "jpg"
        );
        assert_eq!(picture_ext(b"GIF89a....", false).unwrap(), "gif");
        assert_eq!(picture_ext(b"RIFF\0\0\0\0WEBPVP8 ", false).unwrap(), "webp");
        let svg = b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
        assert!(picture_ext(svg, false).is_err());
        assert_eq!(picture_ext(svg, true).unwrap(), "svg");
        assert!(picture_ext(b"<html>", true).is_err());
        // Microsoft's own card icons may be SVG; a card's picture from
        // anywhere else, or relayed by Teams' URL proxy, may not.
        for u in [
            "https://statics.teams.cdn.office.net/evergreen-assets/icons/x.svg",
            "https://teams.public.onecdn.static.microsoft/evergreen-assets/x.svg",
            "https://res.cdn.office.net/x.svg",
            "https://adaptivecards.microsoft.com/x.svg",
        ] {
            assert!(microsoft_static(u), "{u}");
        }
        for u in [
            "https://evil.example/x.svg",
            "https://office.net.evil.example/x.svg",
            "https://evilmicrosoft.com/x.svg",
            "https://us-prod.asyncgw.teams.microsoft.com/urlp/v1/url/content?url=https%3a%2f%2fevil.example%2fx.svg",
            "https://us-api.asm.skype.com/v1/objects/x/views/imgo",
            "https://contoso.sharepoint.com/x.svg",
            "http://res.cdn.office.net/x.svg",
            "https://user@res.cdn.office.net/x.svg",
        ] {
            assert!(!microsoft_static(u), "{u}");
        }
        assert!(picture_ext(b"", false).is_err());
        // An SVG is judged on where the download ended too: a static host
        // redirecting elsewhere gives none.
        let at = |u: &str| url::Url::parse(u).unwrap();
        let cdn = "https://res.cdn.office.net/x.svg";
        assert!(svg_allowed(false, cdn, Some(&at(cdn))));
        assert!(svg_allowed(
            false,
            cdn,
            Some(&at("https://statics.teams.cdn.office.net/y.svg"))
        ));
        assert!(!svg_allowed(
            false,
            cdn,
            Some(&at("https://evil.example/x.svg"))
        ));
        assert!(!svg_allowed(false, cdn, None));
        assert!(!svg_allowed(
            false,
            "https://evil.example/x.svg",
            Some(&at(cdn))
        ));
        // The app catalog's icons (the caller allows SVG) stay allowed.
        assert!(svg_allowed(true, "https://evil.example/x.svg", None));
    }

    /// Card pictures stop at the byte cap and the time limit, against a
    /// local server (plain http and loopback are refused by the functions
    /// themselves, so the fetch helpers are driven directly).
    #[tokio::test]
    async fn remote_pictures_are_capped_and_timed() {
        use crate::net::mock::{chunk, serve};
        let ms = std::time::Duration::from_millis(1);
        let piece = vec![0u8; 64 * 1024];
        let url = serve(
            "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked",
            vec![chunk(&piece); 400],
            ms,
        )
        .await;
        let http = reqwest::Client::new();
        let e = fetch_capped(&http, &url, 1024 * 1024).await.unwrap_err();
        assert!(e.to_string().contains("larger than"), "{e}");
        // A server that trickles its body forever is cut off by the timeout.
        let url = serve(
            "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked",
            vec![chunk(b"x"); 1000],
            std::time::Duration::from_millis(50),
        )
        .await;
        let started = std::time::Instant::now();
        let e = picture_within(
            std::time::Duration::from_millis(300),
            fetch_capped(&http, &url, REMOTE_IMAGE_MAX_BYTES),
        )
        .await
        .unwrap_err();
        assert!(e.to_string().contains("too long"), "{e}");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        // Plain http never goes out.
        let dir = std::env::temp_dir().join(format!("ost-card-{}", std::process::id()));
        assert!(remote_image_file(&url, &dir, None, false).await.is_err());
    }

    /// A third-party picture is never fetched from loopback or a private
    /// address, named by address or by a name that resolves only to one:
    /// nothing reaches the local server.
    #[tokio::test]
    async fn card_pictures_skip_private_addresses() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (hit_tx, mut hit) = tokio::sync::mpsc::unbounded_channel::<()>();
        tokio::spawn(async move {
            while let Ok((_s, _)) = listener.accept().await {
                let _ = hit_tx.send(());
            }
        });
        for u in [
            format!("https://127.0.0.1:{port}/a.png"),
            format!("https://localhost:{port}/a.png"),
            format!("https://[::1]:{port}/a.png"),
            "https://10.0.0.1/a.png".to_string(),
            "https://169.254.169.254/a.png".to_string(),
        ] {
            assert!(fetch_anonymous(&u, 1024).await.is_err(), "{u}");
        }
        assert!(hit.try_recv().is_err(), "a private address was contacted");
    }

    #[test]
    fn keys_and_urls_are_teams() {
        assert_eq!(parse_key("like-tone2"), ("like".into(), 2));
        assert_eq!(client_key("like"), "yes");
        assert_eq!(server_key("yes"), "like");
        assert_eq!(server_key("like"), "likeWithFaceMSER");
        assert_eq!(client_key("yes-tone2"), "yes-tone2");
        assert_eq!(parse_key("heart"), ("heart".into(), 0));
        assert_eq!(parse_key("x-tone9"), ("x".into(), 5));
        let c = catalog();
        assert_eq!(
            c.image_url("yes", 60, false).unwrap(),
            "https://teams.public.onecdn.static.microsoft/evergreen-assets/personal-expressions/v2/assets/emoticons/yes/default/60_f.png?v=v70"
        );
        assert_eq!(
            c.image_url("like", 60, false).unwrap(),
            "https://teams.public.onecdn.static.microsoft/evergreen-assets/personal-expressions/v2/assets/emoticons/like/default/60_f.png?v=v37"
        );
        assert_eq!(
            c.image_url("yes-tone2", 30, true).unwrap(),
            "https://teams.public.onecdn.static.microsoft/evergreen-assets/personal-expressions/v2/assets/emoticons/yes/default/30_anim_f_s3.png?v=v70"
        );
        assert!(c.image_url("nope", 30, false).is_none());
        assert_eq!(with_tone(Some(&c), "yes", 3), "yes-tone3");
        assert_eq!(with_tone(Some(&c), "yes", 0), "yes");
        let p = ReactionPrefs::from_properties(&serde_json::json!({"preferredSkinToneIndex": "2"}));
        assert_eq!(p.tone, 2);
        assert_eq!(p.quick, vec!["yes-tone2", "heart", "laugh", "surprised"]);
        let p = ReactionPrefs::from_properties(&serde_json::Value::Null);
        assert_eq!(p.quick, vec!["yes", "heart", "laugh", "surprised"]);
        assert_eq!(c.reaction_name("like-tone1"), "Like");
        assert_eq!(
            c.reaction_name("1f603_grinningfacewithbigeyes"),
            "Grinning face with big eyes"
        );
        assert_eq!(asset_size("medium", true), 60);
        assert_eq!(asset_size("medium", false), 30);
        assert_eq!(asset_size("small", false), 20);
        let base: Vec<String> = DEFAULT_RECENT_REACTIONS
            .iter()
            .map(std::string::ToString::to_string)
            .collect();
        let r = note_recent(&base, "fire");
        assert_eq!(
            (r[0].as_str(), r[1].as_str(), r.len()),
            ("fire", "surprised", 36)
        );
        let r = note_recent(&base, "like-tone2");
        assert_eq!(
            (r[0].as_str(), r.len(), r.last().unwrap().as_str()),
            ("like", 36, "highfive")
        );
    }
}

#[cfg(test)]
#[path = "emoticons_net_tests.rs"]
mod net_tests;

#[cfg(test)]
#[cfg_attr(ost_coverage, coverage(off))]
mod gzip_picture_tests {
    #[test]
    fn gzip_pictures_inflate_within_the_cap() {
        use std::io::Write;
        let png = b"\x89PNG\r\n\x1a\n0123456789";
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(png).unwrap();
        let gz = z.finish().unwrap();
        assert_eq!(crate::net::gunzip_capped(&gz, 1024).unwrap(), png);
        assert!(crate::net::gunzip_capped(&gz, 4).is_err());
        assert!(crate::net::gunzip_capped(b"not gzip", 1024).is_err());
    }
}

#[cfg(test)]
#[path = "emoticons_fun_media_tests.rs"]
mod fun_media_tests;
