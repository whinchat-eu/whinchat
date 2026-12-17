//! The pure part of the update check: versions and the reading of the
//! releases answer. It depends on nothing but `serde_json`, so the fuzz crate
//! compiles it from this file (target `update_release_json`).

use std::cmp::Ordering;

use serde_json::Value;

// ---- versions ----

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pre {
    Num(u64),
    Text(String),
}

impl Ord for Pre {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            // Numbers rank below text.
            (Self::Num(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Num(_)) => Ordering::Greater,
        }
    }
}

impl PartialOrd for Pre {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A semantic version (`1.2.3`, `1.2.3-alpha.1`); build metadata is ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<Pre>,
}

impl Version {
    /// `v1.2.3-rc.1+build5` and `1.2.3` parse; anything else does not.
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        let t = t.strip_prefix('v').unwrap_or(t);
        let t = t.split('+').next()?;
        let (core, pre) = match t.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (t, None),
        };
        let mut nums = core.split('.');
        let mut core3 = [0u64; 3];
        for slot in &mut core3 {
            let part = nums.next()?;
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *slot = part.parse().ok()?;
        }
        if nums.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(p) => p
                .split('.')
                .map(|id| {
                    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    {
                        None
                    } else if id.bytes().all(|b| b.is_ascii_digit()) {
                        id.parse().ok().map(Pre::Num)
                    } else {
                        Some(Pre::Text(id.to_string()))
                    }
                })
                .collect::<Option<Vec<_>>>()?,
        };
        Some(Self { core: core3, pre })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }

    /// `1.2.3` or `1.2.3-alpha.1`, as shown.
    pub fn text(&self) -> String {
        let mut s = format!("{}.{}.{}", self.core[0], self.core[1], self.core[2]);
        if !self.pre.is_empty() {
            s.push('-');
            let ids: Vec<String> = self
                .pre
                .iter()
                .map(|p| match p {
                    Pre::Num(n) => n.to_string(),
                    Pre::Text(t) => t.clone(),
                })
                .collect();
            s.push_str(&ids.join("."));
        }
        s
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core.cmp(&other.core).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                // A release is above its own pre-releases.
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

// ---- reading the answer ----

/// A newer version that exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Available {
    pub version: String,
    /// The page of the release on GitHub: always `https://github.com/<repo>/releases/...`.
    pub url: String,
}

fn safe_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 64
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
}

/// `url` when it is a page of the project's releases, else `None`.
pub fn release_url_ok(url: &str, repo: &str) -> bool {
    let prefix = format!("https://github.com/{repo}/releases");
    url.strip_prefix(&prefix).is_some_and(|rest| {
        (rest.is_empty() || rest.starts_with('/')) && !url.chars().any(char::is_control)
    }) && url.len() <= 300
}

/// The newest release above `current` in the answer of the releases API.
/// Pre-releases count only for a program that is a pre-release itself;
/// drafts never. Anything unreadable gives `None`.
pub fn newest_above(current: &Version, body: &str, repo: &str) -> Option<Available> {
    let v: Value = serde_json::from_str(body).ok()?;
    let list = match &v {
        Value::Array(a) => a.as_slice(),
        Value::Object(_) => std::slice::from_ref(&v),
        _ => return None,
    };
    let mut best: Option<(Version, String, String)> = None;
    for r in list.iter().take(100) {
        let flag = |k: &str| r.get(k).and_then(Value::as_bool).unwrap_or(false);
        let Some(tag) = r
            .get("tag_name")
            .and_then(Value::as_str)
            .filter(|t| safe_tag(t))
        else {
            continue;
        };
        let Some(ver) = Version::parse(tag) else {
            continue;
        };
        if flag("draft")
            || ((flag("prerelease") || ver.is_prerelease()) && !current.is_prerelease())
        {
            continue;
        }
        if ver <= *current || best.as_ref().is_some_and(|(b, _, _)| ver <= *b) {
            continue;
        }
        let url = r
            .get("html_url")
            .and_then(Value::as_str)
            .filter(|u| release_url_ok(u, repo))
            .map_or_else(
                || format!("https://github.com/{repo}/releases/tag/{tag}"),
                str::to_string,
            );
        best = Some((ver, tag.to_string(), url));
    }
    best.map(|(ver, _, url)| Available {
        version: ver.text(),
        url,
    })
}
