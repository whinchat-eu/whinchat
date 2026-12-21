//! Finding a person's key: the addresses to ask (Web Key Directory, HKP and
//! VKS key servers) and the check of what comes back. This crate does no
//! network I/O: the interface fetches the URLs through its own TLS stack and
//! traffic log, only when the person asks, and hands the bytes to
//! [`accept_wkd`] / [`accept_keyserver`].
//!
//! Whatever a server sends is untrusted: a key is only accepted when it is the
//! key that was asked for (the fingerprint, or a self-signed user ID with the
//! address that was asked for), is within the size limits of
//! [`crate::keys::parse_certs`], and is then handled like any imported key
//! (a different key for a known address waits for the person).

use std::time::SystemTime;

use sequoia_openpgp::Cert;
use sequoia_openpgp::types::HashAlgorithm;

use crate::Error;
use crate::keys::{emails, fp_hex, normalize_fingerprint, parse_certs};

/// The z-base-32 alphabet of the Web Key Directory hash.
const ZBASE32: &[u8; 32] = b"ybndrfg8ejkmcpqxot1uwisza345h769";
/// The most bytes of an e-mail address that is looked up.
const MAX_ADDRESS: usize = 254;

/// A lookup address split in local part and domain; both ASCII. Addresses with
/// other characters (internationalized) are refused, not guessed at.
fn split_address(addr: &str) -> Result<(&str, String), Error> {
    let addr = addr.trim();
    if addr.is_empty() || addr.len() > MAX_ADDRESS {
        return Err(Error::Malformed);
    }
    let (local, domain) = addr.rsplit_once('@').ok_or(Error::Malformed)?;
    let local_ok = !local.is_empty()
        && local.len() <= 64
        && local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~.".contains(&b));
    let domain = domain.to_ascii_lowercase();
    let domain_ok = domain.len() <= 253
        && domain.contains('.')
        // An address in any spelling (`127.0.0.1`, `2130706433`, `0x7f.1`) is not a mail
        // domain: no top-level domain is a number or starts with `0x`.
        && !domain
            .rsplit('.')
            .next()
            .is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()) || l.starts_with("0x"))
        && !domain.starts_with(['.', '-'])
        && !domain.ends_with(['.', '-'])
        && !domain.contains("..")
        && domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    if local_ok && domain_ok {
        Ok((local, domain))
    } else {
        Err(Error::Malformed)
    }
}

/// The z-base-32 text of the SHA-1 of the lower-cased local part.
fn wkd_hash(local: &str) -> Result<String, Error> {
    let mut ctx = HashAlgorithm::SHA1
        .context()
        .map_err(|_| Error::Failed)?
        .for_digest();
    ctx.update(local.to_ascii_lowercase().as_bytes());
    let digest = ctx.into_digest().map_err(|_| Error::Failed)?;
    let mut out = String::with_capacity(32);
    // 160 bits as 32 groups of five.
    let mut acc: u32 = 0;
    let mut bits = 0;
    for b in digest {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ZBASE32[((acc >> bits) & 31) as usize] as char);
        }
    }
    Ok(out)
}

fn percent(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The two places a Web Key Directory may keep a key. Ask `advanced` first;
/// ask `direct` only when the first has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WkdUrls {
    pub advanced: String,
    pub direct: String,
    /// The hosts that are contacted (for the data sheet and the traffic log).
    pub hosts: [String; 2],
}

/// The Web Key Directory addresses of an e-mail address.
pub fn wkd_urls(address: &str) -> Result<WkdUrls, Error> {
    let (local, domain) = split_address(address)?;
    let hash = wkd_hash(local)?;
    let l = percent(local);
    let advanced_host = format!("openpgpkey.{domain}");
    Ok(WkdUrls {
        advanced: format!(
            "https://{advanced_host}/.well-known/openpgpkey/{domain}/hu/{hash}?l={l}"
        ),
        direct: format!("https://{domain}/.well-known/openpgpkey/hu/{hash}?l={l}"),
        hosts: [advanced_host, domain],
    })
}

/// The keys of a Web Key Directory answer that belong to `address`.
pub fn accept_wkd(data: &[u8], address: &str, now: SystemTime) -> Result<Vec<Cert>, Error> {
    let (local, domain) = split_address(address)?;
    let want = format!("{}@{}", local.to_ascii_lowercase(), domain);
    only_with_address(parse_certs(data)?, &want, now)
}

fn only_with_address(certs: Vec<Cert>, want: &str, now: SystemTime) -> Result<Vec<Cert>, Error> {
    let found: Vec<Cert> = certs
        .into_iter()
        .filter(|c| emails(c, now).iter().any(|e| e == want))
        .map(Cert::strip_secret_key_material)
        .collect();
    if found.is_empty() {
        Err(Error::UnknownRecipient(want.into()))
    } else {
        Ok(found)
    }
}

/// How a key server is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerKind {
    /// `/pks/lookup?op=get` (HKP, over HTTPS: HKPS).
    Hkp,
    /// `/vks/v1/by-fingerprint/` and `/by-email/` (keys.openpgp.org and Hagrid).
    Vks,
}

impl ServerKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "hkp" => Some(Self::Hkp),
            "vks" => Some(Self::Vks),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Hkp => "hkp",
            Self::Vks => "vks",
        }
    }
}

/// What is looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Query {
    Fingerprint(String),
    Address(String),
}

impl Query {
    /// A fingerprint or an e-mail address as the person typed it.
    pub fn parse(s: &str) -> Result<Self, Error> {
        if let Some(fp) = normalize_fingerprint(s) {
            return Ok(Self::Fingerprint(fp));
        }
        let (l, d) = split_address(s)?;
        Ok(Self::Address(format!("{l}@{d}").to_ascii_lowercase()))
    }
}

/// A key server address that passed the checks: `https` (plain `http` only for
/// a server on this machine), a host name, no credentials, no query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerBase {
    base: String,
    host: String,
}

impl ServerBase {
    pub fn parse(url: &str) -> Result<Self, Error> {
        let url = url.trim();
        if url.is_empty() || url.len() > 200 || !url.is_ascii() {
            return Err(Error::Malformed);
        }
        let (scheme, rest) = url.split_once("://").ok_or(Error::Malformed)?;
        if rest.contains(['?', '#', '@', '\\', ' ']) {
            return Err(Error::Malformed);
        }
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], rest[i..].trim_end_matches('/')),
            None => (rest, ""),
        };
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !h.ends_with(']') || h.starts_with('[') => (h, Some(p)),
            _ => (authority, None),
        };
        if let Some(p) = port
            && (p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(Error::Malformed);
        }
        let host_bare = host.trim_start_matches('[').trim_end_matches(']');
        let loopback = matches!(host_bare, "localhost" | "127.0.0.1" | "::1");
        let host_ok = !host_bare.is_empty()
            && host_bare.len() <= 253
            && host_bare
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-.:".contains(&b));
        let scheme_ok = scheme == "https" || (scheme == "http" && loopback);
        let path_ok = path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._~".contains(&b))
            && !path.contains("..");
        if !(host_ok && scheme_ok && path_ok) {
            return Err(Error::Malformed);
        }
        Ok(Self {
            base: format!("{scheme}://{authority}{path}"),
            host: host_bare.to_string(),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn as_str(&self) -> &str {
        &self.base
    }
}

/// The address to fetch for a lookup.
pub fn keyserver_url(base: &ServerBase, kind: ServerKind, q: &Query) -> String {
    let b = &base.base;
    match (kind, q) {
        (ServerKind::Hkp, Query::Fingerprint(f)) => {
            format!("{b}/pks/lookup?op=get&options=mr&search=0x{f}")
        }
        (ServerKind::Hkp, Query::Address(a)) => {
            format!("{b}/pks/lookup?op=get&options=mr&search={}", percent(a))
        }
        (ServerKind::Vks, Query::Fingerprint(f)) => format!("{b}/vks/v1/by-fingerprint/{f}"),
        (ServerKind::Vks, Query::Address(a)) => format!("{b}/vks/v1/by-email/{}", percent(a)),
    }
}

/// The keys of a key server answer that match the lookup. A key that was not
/// asked for is dropped, never imported.
pub fn accept_keyserver(data: &[u8], q: &Query, now: SystemTime) -> Result<Vec<Cert>, Error> {
    let certs = parse_certs(data)?;
    match q {
        Query::Fingerprint(f) => {
            let found: Vec<Cert> = certs
                .into_iter()
                .filter(|c| fp_hex(&c.fingerprint()) == *f)
                .map(Cert::strip_secret_key_material)
                .collect();
            if found.is_empty() {
                Err(Error::UnknownRecipient(f.clone()))
            } else {
                Ok(found)
            }
        }
        Query::Address(a) => only_with_address(certs, a, now),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{generate, now, public_armor};

    #[test]
    fn the_hash_matches_the_specification_example() {
        assert_eq!(
            wkd_hash("Joe.Doe").unwrap(),
            "iy9q119eutrkn8s1mk4r39qejnbu3n5q"
        );
        let u = wkd_urls("Joe.Doe@Example.ORG").unwrap();
        assert_eq!(
            u.advanced,
            "https://openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/iy9q119eutrkn8s1mk4r39qejnbu3n5q?l=Joe.Doe"
        );
        assert_eq!(
            u.direct,
            "https://example.org/.well-known/openpgpkey/hu/iy9q119eutrkn8s1mk4r39qejnbu3n5q?l=Joe.Doe"
        );
        assert_eq!(u.hosts, ["openpgpkey.example.org", "example.org"]);
    }

    #[test]
    fn the_local_part_is_percent_encoded_and_bad_addresses_refused() {
        let u = wkd_urls("a+b@example.invalid").unwrap();
        assert!(u.direct.ends_with("?l=a%2Bb"));
        for bad in [
            "",
            "nobody",
            "@example.invalid",
            "a@b",
            "a@.invalid",
            "a b@example.invalid",
            "a@exa mple.invalid",
            "a@example..invalid",
            "ä@example.invalid",
            "a@exämple.invalid",
            "a@example.invalid/../x",
            &format!("{}@example.invalid", "a".repeat(65)),
        ] {
            assert!(wkd_urls(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_wkd_answer_must_carry_the_address_asked_for() {
        let a = generate("amy@example.invalid", None);
        let b = generate("ben@example.invalid", None);
        let both = [public_armor(&a), public_armor(&b)].concat();
        let got = accept_wkd(&both, "Amy@Example.Invalid", now()).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].fingerprint(), a.fingerprint());
        assert!(accept_wkd(&both, "cy@example.invalid", now()).is_err());
        assert!(accept_wkd(b"junk", "amy@example.invalid", now()).is_err());
        // Secret material in an answer is dropped.
        let tsk = crate::testing::secret_armor(&a);
        assert!(!accept_wkd(&tsk, "amy@example.invalid", now()).unwrap()[0].is_tsk());
    }

    #[test]
    fn key_server_addresses_and_answers() {
        let base = ServerBase::parse("https://keys.example.invalid/").unwrap();
        let fp = "AB".repeat(20);
        let q = Query::parse(&format!("0x{}", fp.to_lowercase())).unwrap();
        assert_eq!(q, Query::Fingerprint(fp.clone()));
        assert_eq!(
            keyserver_url(&base, ServerKind::Hkp, &q),
            format!("https://keys.example.invalid/pks/lookup?op=get&options=mr&search=0x{fp}")
        );
        assert_eq!(
            keyserver_url(&base, ServerKind::Vks, &q),
            format!("https://keys.example.invalid/vks/v1/by-fingerprint/{fp}")
        );
        let qa = Query::parse("Amy@Example.Invalid").unwrap();
        assert_eq!(
            keyserver_url(&base, ServerKind::Vks, &qa),
            "https://keys.example.invalid/vks/v1/by-email/amy%40example.invalid"
        );
        let a = generate("amy@example.invalid", None);
        let other = generate("other@example.invalid", None);
        let data = [public_armor(&a), public_armor(&other)].concat();
        let got = accept_keyserver(
            &data,
            &Query::Fingerprint(crate::keys::fp_hex(&a.fingerprint())),
            now(),
        )
        .unwrap();
        assert_eq!(got.len(), 1);
        assert!(accept_keyserver(&data, &Query::Fingerprint(fp), now()).is_err());
        assert_eq!(accept_keyserver(&data, &qa, now()).unwrap().len(), 1);
    }

    #[test]
    fn a_mail_domain_that_is_an_address_is_not_looked_up() {
        // The lookup address comes from the other side of a chat; it must not aim the
        // request at an address of this machine or network.
        for bad in [
            "bob@127.0.0.1",
            "bob@10.0.0.5",
            "bob@2130706433",
            "bob@0x7f.1",
            "bob@127.1",
            "bob@example.123",
            "bob@[::1]",
            "bob@::1",
        ] {
            assert!(wkd_urls(bad).is_err(), "{bad:?}");
            assert!(accept_wkd(b"", bad, now()).is_err(), "{bad:?}");
        }
        // Names go on to the egress check of the interface (private addresses, proxy rules).
        for domain in ["wiki.corp", "mail.example.co.uk"] {
            assert!(wkd_urls(&format!("bob@{domain}")).is_ok(), "{domain}");
        }
    }

    #[test]
    fn key_server_base_addresses_are_checked() {
        assert!(ServerBase::parse("https://keys.example.invalid").is_ok());
        assert!(ServerBase::parse("https://keys.example.invalid:11371/sub").is_ok());
        assert!(ServerBase::parse("http://127.0.0.1:8080").is_ok());
        assert!(ServerBase::parse("http://localhost:8080/x").is_ok());
        assert!(ServerBase::parse("http://[::1]:8080").is_ok());
        for bad in [
            "",
            "keys.example.invalid",
            "http://keys.example.invalid",
            "ftp://keys.example.invalid",
            "https://user@keys.example.invalid",
            "https://keys.example.invalid?x=1",
            "https://keys.example.invalid/#f",
            "https://keys.example.invalid/../x",
            "https://keys example",
            "https://",
            "https://keys.example.invalid:port",
            "https://ké.example.invalid",
        ] {
            assert!(ServerBase::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            ServerBase::parse("https://K.example.invalid/a/")
                .unwrap()
                .as_str(),
            "https://K.example.invalid/a"
        );
    }
}
