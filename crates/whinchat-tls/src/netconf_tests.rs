use std::collections::BTreeMap;

use super::netconf::*;
use super::test_server::Authority;

fn pem() -> String {
    Authority::new().ca_pem()
}

#[test]
fn a_certificate_file_is_read_and_a_bundle_too() {
    let one = pem();
    let ders = parse_ca_pem(one.as_bytes()).unwrap();
    assert_eq!(ders.len(), 1);
    let two = format!("{one}\n{}", pem());
    assert_eq!(parse_ca_pem(two.as_bytes()).unwrap().len(), 2);
    // Text around the blocks is allowed (openssl dumps), the certificate is the same.
    let text = format!("subject=x\n{one}\n");
    assert_eq!(parse_ca_pem(text.as_bytes()).unwrap(), ders);
    assert_eq!(pem_of(&ders[0]).trim(), one.trim());
    assert_eq!(fingerprint(&ders[0]).len(), 32 * 3 - 1);
}

#[test]
fn files_that_are_not_just_certificates_are_refused() {
    assert_eq!(parse_ca_pem(b""), Err(CaError::Empty));
    assert_eq!(parse_ca_pem(b"hello"), Err(CaError::Empty));
    assert_eq!(
        parse_ca_pem(b"-----BEGIN CERTIFICATE-----\n!!!\n-----END CERTIFICATE-----\n"),
        Err(CaError::Invalid)
    );
    // Valid base64, but not a certificate.
    assert_eq!(
        parse_ca_pem(b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n"),
        Err(CaError::Invalid)
    );
    // Built in pieces: a test fixture must not look like a leaked key to the scanners.
    let kind = "PRIVATE";
    let key = format!(
        "{}\n-----BEGIN {kind} KEY-----\nAAAA\n-----END {kind} KEY-----\n",
        pem()
    );
    assert_eq!(parse_ca_pem(key.as_bytes()), Err(CaError::PrivateKey));
    let rsa = b"-----BEGIN RSA PRIVATE KEY-----\n";
    assert_eq!(parse_ca_pem(rsa), Err(CaError::PrivateKey));
    assert_eq!(
        parse_ca_pem(&vec![b'a'; MAX_PEM_BYTES + 1]),
        Err(CaError::TooBig)
    );
    let many = pem().repeat(MAX_CA_CERTS + 1);
    assert_eq!(parse_ca_pem(many.as_bytes()), Err(CaError::TooMany));
    assert_eq!(parse_ca_pem(&[0xff, 0x00, 0x2d, 0x2d]), Err(CaError::Empty));
}

#[test]
fn extra_roots_are_capped() {
    set_extra_roots(vec![vec![1; MAX_CERT_DER + 1]]);
    assert!(extra_roots().is_empty());
    set_extra_roots(vec![vec![1; MAX_CERT_DER]; 20]);
    assert!(extra_roots().len() <= MAX_CA_DER_TOTAL / MAX_CERT_DER);
    set_extra_roots(Vec::new());
}

#[test]
fn proxy_addresses_are_checked() {
    assert_eq!(
        check_proxy_url("http://proxy.example.invalid:3128", false).unwrap(),
        "http://proxy.example.invalid:3128"
    );
    assert_eq!(
        check_proxy_url(" https://p.example.invalid ", false).unwrap(),
        "https://p.example.invalid:443"
    );
    assert_eq!(
        check_proxy_url("http://p.example.invalid", false).unwrap(),
        "http://p.example.invalid:80"
    );
    for bad in [
        "",
        "p.example.invalid:3128",
        "socks5://p.example.invalid:1080",
        "ftp://x",
        "http://",
        "http://:80",
    ] {
        assert_eq!(check_proxy_url(bad, false), Err(ProxyError::Url), "{bad}");
    }
    for bad in [
        "http://u:p@p.example.invalid:1",
        "http://u@p.example.invalid:1",
        "http://p.example.invalid:1/x",
        "http://p.example.invalid:1?a=b",
        "http://p.example.invalid:1/#f",
    ] {
        assert_eq!(check_proxy_url(bad, false), Err(ProxyError::Extra), "{bad}");
    }
    // Credentials never cross a plain-HTTP hop.
    assert_eq!(
        check_proxy_url("http://p.example.invalid:1", true),
        Err(ProxyError::CredentialsNeedHttps)
    );
    assert!(check_proxy_url("https://p.example.invalid:1", true).is_ok());
    assert_eq!(
        check_proxy_url(
            &format!("http://{}.example.invalid", "a".repeat(400)),
            false
        ),
        Err(ProxyError::Url)
    );
    // Short as typed, too long in the stored form (punycode): refused now, not stored and
    // then read back as a blocked proxy.
    let long = format!("http://{}de:8080", "ü.".repeat(93));
    assert!(long.len() <= 300);
    assert_eq!(check_proxy_url(&long, false), Err(ProxyError::Url));
    assert!(check_no_proxy("localhost, .corp.example, 10.0.0.0/8, *.lan").is_ok());
    assert!(check_no_proxy("a;b").is_err());
    assert!(check_no_proxy("a\nb").is_err());
}

fn manual(auth: bool) -> NetConf {
    NetConf {
        extra_roots: vec![Authority::new().ca_der()],
        proxy: ProxyMode::Manual {
            url: if auth {
                "https://p.example.invalid:8443"
            } else {
                "http://p.example.invalid:3128"
            }
            .into(),
            no_proxy: "localhost,.corp.example".into(),
            auth,
        },
        require_proxy: false,
    }
}

#[test]
fn options_round_trip_and_never_carry_credentials() {
    for auth in [false, true] {
        let conf = manual(auth);
        let mut opts = BTreeMap::new();
        conf.to_options(&mut opts);
        assert!(opts.values().all(|v| !v.contains("secret")));
        assert_eq!(NetConf::from_options(&opts), conf);
    }
    let mut opts = BTreeMap::new();
    NetConf {
        extra_roots: vec![],
        proxy: ProxyMode::Direct,
        require_proxy: false,
    }
    .to_options(&mut opts);
    assert_eq!(NetConf::from_options(&opts).proxy, ProxyMode::Direct);
    // A blocked setting stays blocked in the host, it does not turn into the system proxy.
    let mut opts = BTreeMap::new();
    NetConf {
        extra_roots: vec![],
        proxy: ProxyMode::Blocked,
        require_proxy: false,
    }
    .to_options(&mut opts);
    assert_eq!(NetConf::from_options(&opts).proxy, ProxyMode::Blocked);
    assert_eq!(NetConf::from_options(&BTreeMap::new()), NetConf::default());
}

#[test]
fn broken_options_never_fall_back_to_a_direct_connection() {
    let bad =
        |k: &str, v: &str| NetConf::from_options(&BTreeMap::from([(k.to_string(), v.to_string())]));
    assert_eq!(bad(OPT_PROXY, "socks5://x:1").proxy, ProxyMode::Blocked);
    assert_eq!(bad(OPT_PROXY, "http://u:p@x:1").proxy, ProxyMode::Blocked);
    let env = bad(OPT_PROXY, "garbage").env(None);
    assert!(
        env.iter()
            .any(|(k, v)| *k == "HTTPS_PROXY"
                && v.as_deref().is_some_and(|v| v.contains(".invalid")))
    );
    // Credentials flag with a plain-HTTP proxy: refused.
    let o = BTreeMap::from([
        (OPT_PROXY.to_string(), "http://x.invalid:1".to_string()),
        (OPT_PROXY_AUTH.to_string(), "true".to_string()),
    ]);
    assert_eq!(NetConf::from_options(&o).proxy, ProxyMode::Blocked);
    // A broken root list ends at the first bad item; the good ones before stay.
    let good = Authority::new().ca_der();
    let list = format!(
        "{},{}",
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &good),
        "AAAA"
    );
    let c = bad(OPT_EXTRA_CA, &list);
    assert_eq!(c.extra_roots, vec![good]);
    assert!(
        bad(OPT_EXTRA_CA, &"A".repeat(MAX_CA_DER_TOTAL * 2 + 1))
            .extra_roots
            .is_empty()
    );
    // A broken exception list drops the exceptions, not the proxy.
    let o = BTreeMap::from([
        (OPT_PROXY.to_string(), "http://x.invalid:1".to_string()),
        (OPT_NO_PROXY.to_string(), "a;b".to_string()),
    ]);
    assert!(
        matches!(NetConf::from_options(&o).proxy, ProxyMode::Manual { ref no_proxy, .. } if no_proxy.is_empty())
    );
}

#[test]
fn the_environment_follows_the_setting() {
    assert!(NetConf::default().env(None).is_empty());
    let direct = NetConf {
        proxy: ProxyMode::Direct,
        ..NetConf::default()
    }
    .env(None);
    assert!(direct.iter().all(|(_, v)| v.is_none()) && direct.len() == 8);
    let env = manual(true).env(Some("alice:p@ss/w:rd"));
    let https = env
        .iter()
        .find(|(k, _)| *k == "HTTPS_PROXY")
        .unwrap()
        .1
        .clone()
        .unwrap();
    // The credentials are in the address, percent-encoded; the scheme is https.
    assert!(
        https.starts_with("https://alice:p%40ss%2Fw%3Ard@p.example.invalid:8443"),
        "{https}"
    );
    let no = env
        .iter()
        .find(|(k, _)| *k == "NO_PROXY")
        .unwrap()
        .1
        .clone();
    assert_eq!(no.as_deref(), Some("localhost,.corp.example"));
    // Without the credentials in the store the address stays plain.
    let plain = manual(true).env(None);
    let p = plain
        .iter()
        .find(|(k, _)| *k == "HTTPS_PROXY")
        .unwrap()
        .1
        .clone()
        .unwrap();
    assert!(!p.contains('@'));
    assert_eq!(manual(false).proxy_port(), Some(3128));
    assert_eq!(manual(true).proxy_port(), Some(8443));
    assert_eq!(NetConf::default().proxy_port(), None);
}

#[test]
fn proxy_credentials_reach_the_readers_of_the_environment_unchanged() {
    for (user, pass) in [
        ("alice", "Pa%42word"),
        ("100%", "%zz%"),
        ("a@b %25", "p@ss/w:rd é#?[]"),
    ] {
        let env = manual(true).env(Some(&format!("{user}:{pass}")));
        let https = env
            .iter()
            .find(|(k, _)| *k == "HTTPS_PROXY")
            .and_then(|(_, v)| v.clone())
            .unwrap();
        // reqwest (hyper-util) splits at the first `@` and the first `:`, the URL parser at
        // the last `@`: both must see the same user and password.
        let userinfo = https
            .split_once("://")
            .unwrap()
            .1
            .split_once('@')
            .unwrap()
            .0;
        let parsed = url::Url::parse(&https).unwrap();
        assert_eq!(
            userinfo,
            format!("{}:{}", parsed.username(), parsed.password().unwrap())
        );
        // The reader of the environment percent-decodes, as hyper-util and the corp WebSocket do.
        let read = NetConf::default()
            .proxy_for_all(None, &|n: &str| (n == "HTTPS_PROXY").then(|| https.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(
            read.credentials,
            Some((user.to_string(), pass.to_string())),
            "{https}"
        );
        assert_eq!(read.url, "https://p.example.invalid:8443");
    }
}
