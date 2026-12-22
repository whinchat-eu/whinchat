use std::collections::HashMap;

use crate::netconf::{NetConf, ProxyMode};
use crate::route::{ProxyTarget, Route, RouteError, no_proxy_matches};

fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    let map: HashMap<&str, &str> = pairs.iter().copied().collect();
    move |k| map.get(k).map(|v| (*v).to_string())
}

fn manual(no_proxy: &str, auth: bool) -> NetConf {
    NetConf {
        proxy: ProxyMode::Manual {
            url: if auth {
                "https://p.example.invalid:8443"
            } else {
                "http://p.example.invalid:3128"
            }
            .into(),
            no_proxy: no_proxy.into(),
            auth,
        },
        ..NetConf::default()
    }
}

fn proxy_url(r: Result<Route, RouteError>) -> Option<String> {
    match r {
        Ok(Route::Proxy(p)) => Some(p.url),
        _ => None,
    }
}

#[test]
fn the_exception_list() {
    let list =
        "localhost, .corp.example, *.lan, 10.0.0.0/8, 192.168.1.7, fd00::/8, db.example:5432, ::1";
    for host in [
        "localhost",
        "LOCALHOST.",
        "corp.example",
        "a.b.corp.example",
        "printer.lan",
        "10.1.2.3",
        "192.168.1.7",
        "fd12::1",
        "db.example",
        "x.db.example",
        "[::1]",
    ] {
        assert!(no_proxy_matches(list, host), "{host}");
    }
    for host in [
        "",
        "example",
        "evilcorp.example",
        "corp.example.evil.invalid",
        "11.0.0.1",
        "192.168.1.8",
        "fe80::1",
        "10.example",
        "plugins.example.com",
    ] {
        assert!(!no_proxy_matches(list, host), "{host:?}");
    }
    assert!(no_proxy_matches("*", "anything.example"));
    assert!(!no_proxy_matches("", "anything.example"));
    // Hostile lists never panic and never match by accident.
    for list in [
        ",,,",
        "/",
        "1.2.3.4/99",
        "/8",
        "10.0.0.0/",
        "::/129",
        ".",
        "*.",
        ":80",
        "[",
        "a/b/c",
    ] {
        assert!(!no_proxy_matches(list, "x.example"), "{list:?}");
    }
    assert!(no_proxy_matches("10.0.0.0/0", "8.8.8.8"));
    assert!(!no_proxy_matches("10.0.0.0/8", "::ffff:10.0.0.1")); // a family does not match the other
}

#[test]
fn a_manual_proxy_serves_every_host_but_the_exceptions() {
    let conf = manual("localhost,.corp.example", false);
    let env = env_of(&[]);
    assert_eq!(
        proxy_url(conf.route("gifs.example.com", None, &env)),
        Some("http://p.example.invalid:3128".into())
    );
    assert_eq!(
        conf.route("wiki.corp.example", None, &env),
        Ok(Route::Direct)
    );
}

#[test]
fn credentials_only_for_the_setting_that_has_them_and_never_in_debug() {
    let env = env_of(&[]);
    let conf = manual("", true);
    let Ok(Route::Proxy(t)) = conf.route("a.example.com", Some("alice:pw:x"), &env) else {
        panic!("proxy expected");
    };
    assert_eq!(t.credentials, Some(("alice".into(), "pw:x".into())));
    assert!(!format!("{t:?}").contains("alice") && !format!("{t:?}").contains("pw"));
    // The secret store has a value but the setting says "no login": not sent.
    let plain = manual("", false);
    let Ok(Route::Proxy(t)) = plain.route("a.example.com", Some("alice:pw"), &env) else {
        panic!("proxy expected");
    };
    assert_eq!(t.credentials, None);
}

#[test]
fn the_system_setting_reads_the_environment() {
    let conf = NetConf::default();
    // No variable: direct.
    assert_eq!(
        conf.route("a.example.com", None, &env_of(&[])),
        Ok(Route::Direct)
    );
    let env = env_of(&[
        ("https_proxy", "proxy.example.invalid:3128"),
        ("NO_PROXY", ".corp.example"),
    ]);
    assert_eq!(
        proxy_url(conf.route("a.example.com", None, &env)),
        Some("http://proxy.example.invalid:3128".into())
    );
    assert_eq!(conf.route("x.corp.example", None, &env), Ok(Route::Direct));
    // A login in the address becomes credentials, percent-decoded, and leaves the address.
    let env = env_of(&[("ALL_PROXY", "https://al%69ce:p%40ss@proxy.example.invalid")]);
    let Ok(Route::Proxy(t)) = conf.route("a.example.com", None, &env) else {
        panic!("proxy expected");
    };
    assert_eq!(t.url, "https://proxy.example.invalid:443");
    assert_eq!(t.credentials, Some(("alice".into(), "p@ss".into())));
}

#[test]
fn an_unusable_proxy_variable_never_becomes_a_direct_connection() {
    let conf = NetConf::default();
    for bad in [
        "socks5://proxy.example.invalid:1080",
        "ftp://proxy.example.invalid",
        "http://",
        "http://proxy.example.invalid/path",
        "http://proxy.example.invalid?x=1",
        "http://[::1",
    ] {
        let pairs = [("HTTPS_PROXY", bad)];
        let env = env_of(&pairs);
        assert_eq!(
            conf.route("a.example.com", None, &env),
            Err(RouteError::Setting),
            "{bad}"
        );
    }
    // Excepted hosts do not read the variable at all.
    let env = env_of(&[("HTTPS_PROXY", "socks5://x"), ("NO_PROXY", "a.example.com")]);
    assert_eq!(conf.route("a.example.com", None, &env), Ok(Route::Direct));
}

#[test]
fn blocked_and_direct_settings() {
    let env = env_of(&[("HTTPS_PROXY", "http://proxy.example.invalid:3128")]);
    let blocked = NetConf {
        proxy: ProxyMode::Blocked,
        ..NetConf::default()
    };
    assert_eq!(
        blocked.route("a.example.com", None, &env),
        Err(RouteError::Setting)
    );
    assert_eq!(
        blocked.transport_proxy(None, &env),
        Err(RouteError::Setting)
    );
    // Direct overrides the environment.
    let direct = NetConf {
        proxy: ProxyMode::Direct,
        ..NetConf::default()
    };
    assert_eq!(direct.route("a.example.com", None, &env), Ok(Route::Direct));
}

#[test]
fn the_policy_turns_every_direct_route_into_an_error() {
    let env = env_of(&[]);
    for proxy in [ProxyMode::System, ProxyMode::Direct] {
        let conf = NetConf {
            proxy,
            require_proxy: true,
            ..NetConf::default()
        };
        assert_eq!(
            conf.route("a.example.com", None, &env),
            Err(RouteError::ProxyRequired)
        );
        assert_eq!(
            conf.transport_proxy(None, &env),
            Err(RouteError::ProxyRequired)
        );
    }
    // An exception is a direct connection, too.
    let mut conf = manual("a.example.com", false);
    conf.require_proxy = true;
    assert_eq!(
        conf.route("a.example.com", None, &env),
        Err(RouteError::ProxyRequired)
    );
    assert!(conf.route("b.example.com", None, &env).is_ok());
}

#[test]
fn a_transport_with_its_own_connections_gets_one_plain_proxy() {
    let env = env_of(&[]);
    // The exception list cannot apply (the transport dials addresses): the proxy serves all.
    let conf = manual("telegram.example", false);
    assert_eq!(
        conf.transport_proxy(None, &env).unwrap().unwrap().url,
        "http://p.example.invalid:3128"
    );
    // TDLib cannot speak TLS to its proxy.
    assert_eq!(
        manual("", true).transport_proxy(Some("a:b"), &env),
        Err(RouteError::Setting)
    );
    assert_eq!(NetConf::default().transport_proxy(None, &env), Ok(None));
}

#[test]
fn the_host_and_port_of_a_proxy_come_apart_without_brackets_or_a_slash() {
    let target = |url: &str| ProxyTarget {
        url: url.into(),
        credentials: None,
    };
    let hp = |url: &str| target(url).host_port();
    assert_eq!(
        hp("http://proxy.example.invalid:3128"),
        Some(("proxy.example.invalid".into(), 3128))
    );
    assert_eq!(hp("http://[::1]:3128"), Some(("::1".into(), 3128)));
    assert_eq!(
        hp("http://192.0.2.7:8080/"),
        Some(("192.0.2.7".into(), 8080))
    );
    // Whatever the environment says is normalised before it gets here; garbage still fails closed.
    assert_eq!(hp("not a url"), None);
    assert_eq!(hp("http://:3128"), None);
    let env =
        |name: &str| (name == "HTTPS_PROXY").then(|| "http://[2001:db8::1]:3128/".to_string());
    let t = NetConf::default()
        .transport_proxy(None, &env)
        .unwrap()
        .unwrap();
    assert_eq!(t.host_port(), Some(("2001:db8::1".into(), 3128)));
}

#[test]
fn the_deny_list_of_a_host_names_exact_hosts_and_subdomains_only() {
    use crate::route::{host_denied, set_deny_hosts};
    set_deny_hosts(vec![
        "deny.example.invalid".into(),
        "*.zone.example.invalid".into(),
    ]);
    assert!(host_denied("deny.example.invalid"));
    assert!(host_denied("DENY.example.invalid."));
    assert!(host_denied("a.zone.example.invalid"));
    assert!(host_denied("a.b.zone.example.invalid"));
    // `*.suffix` names the subdomains, not the suffix itself, and no look-alike.
    assert!(!host_denied("zone.example.invalid"));
    assert!(!host_denied("xzone.example.invalid"));
    assert!(!host_denied("sub.deny.example.invalid"));
    assert!(!host_denied("other.example.invalid"));
    set_deny_hosts(Vec::new());
    assert!(!host_denied("deny.example.invalid"));
}
