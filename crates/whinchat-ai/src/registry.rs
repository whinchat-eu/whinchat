//! The model registry: which translation models exist, where each file comes from and the
//! SHA-256 and size every file must have. A model is only ever installed from an entry of the
//! registry, and only when every file matches its entry.
//!
//! The registry is JSON, versioned (`"version": 1`) and read from untrusted bytes (the bundled
//! file, or a file the person put in their configuration folder), so the parser is strict and
//! bounded. FUZZ: entry point `parse` (`ai_registry`).
//!
//! ```json
//! { "version": 1,
//!   "models": [ {
//!     "id": "en-de-1.0", "from": "en", "to": "de", "version": "1.0", "licence": "MPL-2.0",
//!     "base_url": "https://models.example.invalid/en-de/1.0/",
//!     "files": [
//!       { "name": "model.intgemm.alphas.bin", "role": "model", "sha256": "<64 hex>", "size": 17000000 },
//!       { "name": "vocab.spm", "role": "vocab", "sha256": "<64 hex>", "size": 800000 },
//!       { "name": "lex.s2t.bin", "role": "shortlist", "sha256": "<64 hex>", "size": 2000000 }
//!     ] } ] }
//! ```

use std::collections::BTreeSet;
use std::fmt;

use serde::Deserialize;
use url::{Host, Url};

/// The most bytes of a registry file that are read.
pub const MAX_REGISTRY_BYTES: usize = 256 * 1024;
/// The most models in one registry.
pub const MAX_MODELS: usize = 512;
/// The most files of one model.
pub const MAX_FILES: usize = 8;
/// The largest single file.
pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// The largest model (all files).
pub const MAX_MODEL_BYTES: u64 = 512 * 1024 * 1024;
/// The registry version this program reads.
pub const VERSION: u32 = 1;

/// What a file of a model is for (the worker's engine configuration names them).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The network.
    Model,
    /// A vocabulary shared by both languages.
    Vocab,
    /// The vocabulary of the source language.
    #[serde(rename = "srcvocab")]
    SourceVocab,
    /// The vocabulary of the target language.
    #[serde(rename = "trgvocab")]
    TargetVocab,
    /// The lexical shortlist (optional speed-up).
    Shortlist,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelFile {
    pub name: String,
    pub role: Role,
    /// 64 lower-case hex digits.
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    /// A plain name (the folder it is installed in).
    pub id: String,
    /// ISO 639-1 codes.
    pub from: String,
    pub to: String,
    pub version: String,
    pub licence: String,
    /// `https://host/dir/`; each file is `base_url` + its name.
    pub base_url: String,
    pub files: Vec<ModelFile>,
}

impl Model {
    /// The only host the download contacts.
    pub fn host(&self) -> String {
        Url::parse(&self.base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default()
    }

    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// The address of one file.
    pub fn file_url(&self, file: &ModelFile) -> String {
        format!("{}{}", self.base_url, file.name)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registry {
    pub models: Vec<Model>,
}

impl Registry {
    pub fn get(&self, id: &str) -> Option<&Model> {
        self.models.iter().find(|m| m.id == id)
    }

    /// The model for a language pair (the newest entry wins: the last one in the file).
    pub fn for_pair(&self, from: &str, to: &str) -> Option<&Model> {
        self.models
            .iter()
            .rev()
            .find(|m| m.from == from && m.to == to)
    }

    /// Entries of `other` replace entries of the same id here; new ids are added.
    pub fn merged(mut self, other: Registry) -> Registry {
        for m in other.models {
            match self.models.iter_mut().find(|x| x.id == m.id) {
                Some(x) => *x = m,
                None => self.models.push(m),
            }
        }
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryError {
    TooLarge,
    Json,
    Version(u32),
    /// What is wrong with which entry.
    Entry(String),
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => f.write_str("the registry is too large"),
            Self::Json => f.write_str("the registry is not valid JSON of the expected shape"),
            Self::Version(v) => write!(f, "registry version {v} is not supported"),
            Self::Entry(e) => write!(f, "bad registry entry: {e}"),
        }
    }
}

impl std::error::Error for RegistryError {}

#[derive(Deserialize)]
struct RawRegistry {
    version: u32,
    models: Vec<RawModel>,
}

#[derive(Deserialize)]
struct RawModel {
    id: String,
    from: String,
    to: String,
    version: String,
    licence: String,
    base_url: String,
    files: Vec<RawFile>,
}

#[derive(Deserialize)]
struct RawFile {
    name: String,
    role: Role,
    sha256: String,
    size: u64,
}

/// A plain name: letters, digits, `-`, `_`, `.`; not empty, not starting with a dot, no `..`, at most
/// `max` bytes. It becomes a folder or file name, so nothing else passes.
pub fn plain_name(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && !s.starts_with('.')
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// `en`, `de`, `pt`, `zh-Hans`...: two or three letters, optionally a script.
pub fn language_code(s: &str) -> bool {
    let (lang, script) = s.split_once('-').unwrap_or((s, ""));
    (2..=3).contains(&lang.len())
        && lang.bytes().all(|b| b.is_ascii_lowercase())
        && (script.is_empty()
            || (script.len() == 4
                && script.bytes().all(|b| b.is_ascii_alphabetic())
                && script.as_bytes()[0].is_ascii_uppercase()))
}

fn bad<T>(id: &str, what: &str) -> Result<T, RegistryError> {
    Err(RegistryError::Entry(format!("{id}: {what}")))
}

/// A download address: `https`, a name (no address literal), the default port, no credentials,
/// no query or fragment, a directory (ends with `/`).
fn base_url_ok(s: &str) -> bool {
    let Ok(u) = Url::parse(s) else { return false };
    u.scheme() == "https"
        && matches!(u.host(), Some(Host::Domain(d)) if d.contains('.') && !d.ends_with('.'))
        && u.port().is_none()
        && u.username().is_empty()
        && u.password().is_none()
        && u.query().is_none()
        && u.fragment().is_none()
        && u.path().ends_with('/')
        && s.len() <= 512
        && u.as_str() == s
}

fn check(raw: RawModel) -> Result<Model, RegistryError> {
    let id = raw.id;
    if !plain_name(&id, 64) {
        return bad(
            &id.chars().take(40).collect::<String>(),
            "id is not a plain name",
        );
    }
    if !language_code(&raw.from) || !language_code(&raw.to) || raw.from == raw.to {
        return bad(&id, "bad language pair");
    }
    if raw.version.is_empty()
        || raw.version.len() > 32
        || !raw
            .version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
    {
        return bad(&id, "bad version");
    }
    if raw.licence.is_empty() || raw.licence.len() > 64 || raw.licence.chars().any(char::is_control)
    {
        return bad(&id, "bad licence");
    }
    if !base_url_ok(&raw.base_url) {
        return bad(
            &id,
            "base_url must be an https directory address of a named host",
        );
    }
    if raw.files.is_empty() || raw.files.len() > MAX_FILES {
        return bad(&id, "number of files");
    }
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    let mut files = Vec::new();
    for f in raw.files {
        if !plain_name(&f.name, 64) || f.name == "config.yml" || !names.insert(f.name.clone()) {
            return bad(&id, "file name");
        }
        if f.sha256.len() != 64
            || !f
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return bad(&id, "sha256 must be 64 lower-case hex digits");
        }
        if f.size == 0 || f.size > MAX_FILE_BYTES {
            return bad(&id, "file size");
        }
        total += f.size;
        files.push(ModelFile {
            name: f.name,
            role: f.role,
            sha256: f.sha256,
            size: f.size,
        });
    }
    if total > MAX_MODEL_BYTES {
        return bad(&id, "model size");
    }
    let count = |r: Role| files.iter().filter(|f| f.role == r).count();
    let vocab_ok =
        (count(Role::Vocab) == 1 && count(Role::SourceVocab) == 0 && count(Role::TargetVocab) == 0)
            || (count(Role::Vocab) == 0
                && count(Role::SourceVocab) == 1
                && count(Role::TargetVocab) == 1);
    if count(Role::Model) != 1 || !vocab_ok || count(Role::Shortlist) > 1 {
        return bad(
            &id,
            "needs one model, its vocabulary or vocabularies, and at most one shortlist",
        );
    }
    Ok(Model {
        id,
        from: raw.from,
        to: raw.to,
        version: raw.version,
        licence: raw.licence,
        base_url: raw.base_url,
        files,
    })
}

/// Parses a registry. Strict: one bad entry rejects the whole file (a half-trusted list is
/// worse than none).
///
/// # Errors
/// [`RegistryError`].
pub fn parse(bytes: &[u8]) -> Result<Registry, RegistryError> {
    if bytes.len() > MAX_REGISTRY_BYTES {
        return Err(RegistryError::TooLarge);
    }
    let raw: RawRegistry = serde_json::from_slice(bytes).map_err(|_| RegistryError::Json)?;
    if raw.version != VERSION {
        return Err(RegistryError::Version(raw.version));
    }
    if raw.models.len() > MAX_MODELS {
        return Err(RegistryError::Entry("too many models".into()));
    }
    let mut ids = BTreeSet::new();
    let mut models = Vec::new();
    for m in raw.models {
        let model = check(m)?;
        if !ids.insert(model.id.clone()) {
            return Err(RegistryError::Entry(format!("{}: duplicate id", model.id)));
        }
        models.push(model);
    }
    Ok(Registry { models })
}

/// The registry that ships with the program (`data/translation-models.json`).
pub fn bundled() -> Registry {
    parse(include_bytes!("../../../data/translation-models.json")).unwrap_or_default()
}

/// The configuration of the engine for `model`, as `bergamot`-style YAML with paths relative
/// to the model's folder. Generated from the registry entry, never read from a download.
pub fn engine_config(model: &Model) -> String {
    let name = |r: Role| {
        model
            .files
            .iter()
            .find(|f| f.role == r)
            .map(|f| f.name.as_str())
    };
    let mut out = String::from("relative-paths: true\nmodels:\n");
    out += &format!("  - {}\n", name(Role::Model).unwrap_or_default());
    out += "vocabs:\n";
    if let Some(v) = name(Role::Vocab) {
        out += &format!("  - {v}\n  - {v}\n");
    } else {
        out += &format!("  - {}\n", name(Role::SourceVocab).unwrap_or_default());
        out += &format!("  - {}\n", name(Role::TargetVocab).unwrap_or_default());
    }
    if let Some(s) = name(Role::Shortlist) {
        out += &format!("shortlist:\n  - {s}\n  - 50\n  - 50\n");
    }
    out += "beam-size: 1\nnormalize: 1.0\nword-penalty: 0\nmax-length-break: 128\n\
            mini-batch-words: 1024\nworkspace: 128\nmax-length-factor: 2.0\nskip-cost: true\n\
            cpu-threads: 1\nquiet: true\nquiet-translation: true\ngemm-precision: int8shiftAlphaAll\n";
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn sample(extra_file: &str) -> String {
        let h = "a".repeat(64);
        format!(
            r#"{{"version":1,"models":[{{"id":"en-de-1.0","from":"en","to":"de","version":"1.0",
            "licence":"MPL-2.0","base_url":"https://models.example.invalid/en-de/1.0/",
            "files":[{{"name":"model.bin","role":"model","sha256":"{h}","size":100}},
            {{"name":"vocab.spm","role":"vocab","sha256":"{h}","size":50}}{extra_file}]}}]}}"#
        )
    }

    #[test]
    fn a_good_registry_parses() {
        let r = parse(sample("").as_bytes()).unwrap();
        let m = r.get("en-de-1.0").unwrap();
        assert_eq!(m.host(), "models.example.invalid");
        assert_eq!(m.total_size(), 150);
        assert_eq!(
            m.file_url(&m.files[0]),
            "https://models.example.invalid/en-de/1.0/model.bin"
        );
        assert_eq!(r.for_pair("en", "de").unwrap().id, "en-de-1.0");
        assert!(r.for_pair("de", "en").is_none());
        let cfg = engine_config(m);
        assert!(cfg.contains("  - model.bin\n") && cfg.contains("relative-paths: true"));
        assert_eq!(cfg.matches("vocab.spm").count(), 2);
    }

    #[test]
    fn a_name_with_two_dots_is_not_plain() {
        assert!(plain_name("en-de-1.0", 64) && plain_name("model.bin", 64));
        for bad in ["a..b", "..", ".x", "a/b", "", "a b"] {
            assert!(!plain_name(bad, 64), "{bad}");
        }
    }

    #[test]
    fn the_bundled_registry_parses() {
        // (An empty list until the project pins models with checksums: see docs/ai.md.)
        let text = include_str!("../../../data/translation-models.json");
        assert!(parse(text.as_bytes()).is_ok());
    }

    #[test]
    fn bad_entries_reject_the_registry() {
        let good = sample("");
        let cases: Vec<(String, &str)> = vec![
            (good.replace("\"version\":1", "\"version\":2"), "version"),
            (good.replace("https://", "http://"), "http"),
            (good.replace("1.0/\"", "1.0\""), "no trailing slash"),
            (
                good.replace("models.example.invalid", "127.0.0.1"),
                "address literal",
            ),
            (
                good.replace("models.example.invalid", "user@models.example.invalid"),
                "creds",
            ),
            (
                good.replace("models.example.invalid", "localhost"),
                "no dot",
            ),
            (good.replace("1.0/\"", "1.0/?x=1\""), "query"),
            (
                good.replace("\"model.bin\"", "\"../model.bin\""),
                "traversal",
            ),
            (good.replace("\"model.bin\"", "\".model.bin\""), "dot file"),
            (
                good.replace("\"model.bin\"", "\"config.yml\""),
                "reserved name",
            ),
            (
                good.replace("\"model.bin\"", "\"vocab.spm\""),
                "duplicate file",
            ),
            (good.replace(&"a".repeat(64), &"A".repeat(64)), "upper hex"),
            (good.replace(&"a".repeat(64), &"a".repeat(63)), "short hash"),
            (good.replace("\"size\":100", "\"size\":0"), "zero size"),
            (
                good.replace("\"size\":100", "\"size\":999999999999"),
                "huge",
            ),
            (
                good.replace("\"from\":\"en\"", "\"from\":\"de\""),
                "same language",
            ),
            (good.replace("\"from\":\"en\"", "\"from\":\"EN\""), "case"),
            (
                good.replace("\"role\":\"model\"", "\"role\":\"vocab\""),
                "no model",
            ),
            (good.replace("en-de-1.0\"", "en/de\""), "id"),
            (good.replace("MPL-2.0", ""), "licence"),
            ("{}".into(), "shape"),
            ("[]".into(), "shape"),
            (String::new(), "empty"),
        ];
        for (text, why) in cases {
            assert!(parse(text.as_bytes()).is_err(), "{why}");
        }
        assert_eq!(
            parse(&vec![b' '; MAX_REGISTRY_BYTES + 1]),
            Err(RegistryError::TooLarge)
        );
    }

    #[test]
    fn duplicate_ids_and_too_many_files_are_refused() {
        let one = sample("");
        let model = one
            .split_once("\"models\":[")
            .unwrap()
            .1
            .trim_end_matches("]}")
            .to_string();
        let two = format!("{{\"version\":1,\"models\":[{model},{model}]}}");
        assert!(parse(two.as_bytes()).is_err());
        let many: String = (0..MAX_FILES)
            .map(|i| {
                format!(
                    ",{{\"name\":\"s{i}.bin\",\"role\":\"shortlist\",\"sha256\":\"{}\",\"size\":1}}",
                    "b".repeat(64)
                )
            })
            .collect();
        assert!(parse(sample(&many).as_bytes()).is_err());
    }

    #[test]
    fn merge_replaces_by_id_and_adds() {
        let a = parse(sample("").as_bytes()).unwrap();
        let mut b = a.clone();
        b.models[0].version = "2.0".into();
        let mut c = a.models[0].clone();
        c.id = "en-fr-1.0".into();
        c.to = "fr".into();
        b.models.push(c);
        let m = a.merged(b);
        assert_eq!(m.models.len(), 2);
        assert_eq!(m.get("en-de-1.0").unwrap().version, "2.0");
    }

    #[test]
    fn hostile_json_is_an_error_not_a_panic() {
        for text in [
            "{\"version\":1,\"models\":[null]}",
            "{\"version\":1,\"models\":[{\"id\":1}]}",
            "{\"version\":1,\"models\":{}}",
            "{\"version\":-1,\"models\":[]}",
            "{\"version\":1,\"models\":[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]}",
            "\u{0}\u{1}",
        ] {
            assert!(parse(text.as_bytes()).is_err(), "{text}");
        }
    }
}
