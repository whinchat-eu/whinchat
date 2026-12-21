use super::*;
use crate::server::Server;
use whinchat_protocol::SecurityPolicy;

fn server() -> Server {
    Server::parse("https://matrix.example.invalid", SecurityPolicy::default()).unwrap()
}

const FLOWS: &str = r#"{"flows":[
  {"type":"m.login.password"},
  {"type":"m.login.sso","identity_providers":[
    {"id":"oidc-demo","name":"Demo Login","brand":"github","icon":"mxc://example.invalid/x"},
    {"id":"saml","name":"  "},
    {"id":"bad id with blanks","name":"Bad"},
    {"id":"oidc-demo","name":"Duplicate"},
    {"name":"No id"},
    {"id":"ctl","name":"A\u0007B\nC"}
  ]},
  {"type":"m.login.token"},
  {"type":"m.login.application_service"}
]}"#;

#[test]
fn the_flows_name_password_sso_and_providers() {
    let o = parse_login_flows(FLOWS.as_bytes()).unwrap();
    assert!(o.password && o.sso);
    let got: Vec<(&str, &str)> = o
        .providers
        .iter()
        .map(|p| (p.id.as_str(), p.name.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("oidc-demo", "Demo Login"),
            ("saml", "saml"),
            ("ctl", "ABC")
        ]
    );
}

#[test]
fn a_server_with_password_only_offers_no_sso() {
    let o = parse_login_flows(br#"{"flows":[{"type":"m.login.password"}]}"#).unwrap();
    assert!(o.password && !o.sso && o.providers.is_empty());
}

#[test]
fn sso_without_providers_lets_the_server_choose() {
    let o = parse_login_flows(br#"{"flows":[{"type":"m.login.sso"}]}"#).unwrap();
    assert!(o.sso && !o.password && o.providers.is_empty());
}

#[test]
fn hostile_flow_documents_are_errors_or_bounded() {
    for bad in [
        &b""[..],
        b"null",
        b"[]",
        b"{}",
        b"{\"flows\":3}",
        b"\xff\xfe",
    ] {
        assert!(parse_login_flows(bad).is_err(), "{bad:?}");
    }
    // Odd members are skipped, not trusted.
    let o = parse_login_flows(
        br#"{"flows":[1,null,"x",{"type":5},{"type":"m.login.sso","identity_providers":"no"}]}"#,
    )
    .unwrap();
    assert!(o.sso && o.providers.is_empty());
    // Thousands of providers and a very long name stay within the caps.
    let many: Vec<String> = (0..5000)
        .map(|i| format!(r#"{{"id":"p{i}","name":"{}"}}"#, "n".repeat(1000)))
        .collect();
    let doc = format!(
        r#"{{"flows":[{{"type":"m.login.sso","identity_providers":[{}]}}]}}"#,
        many.join(",")
    );
    let o = parse_login_flows(doc.as_bytes()).unwrap();
    assert_eq!(o.providers.len(), MAX_PROVIDERS);
    assert!(o.providers.iter().all(|p| p.name.chars().count() <= 100));
    // A provider id that is not a path segment is never listed.
    let o = parse_login_flows(
        br#"{"flows":[{"type":"m.login.sso","identity_providers":[{"id":"../../x","name":"a"},{"id":"a/b","name":"b"},{"id":"a?b","name":"c"},{"id":"..","name":"d"},{"id":".","name":"e"}]}]}"#,
    )
    .unwrap();
    assert!(o.providers.is_empty());
}

#[test]
fn the_redirect_must_be_the_ipv4_loopback_over_http() {
    assert!(check_redirect("http://127.0.0.1:41234/sso/abc").is_ok());
    for bad in [
        "",
        "https://127.0.0.1:1/x",
        "http://localhost:1/x",
        "http://127.0.0.1/x",
        "http://127.0.0.1:0/x",
        "http://[::1]:1/x",
        "http://evil.example.invalid:1/x",
        "http://127.0.0.1.evil.example.invalid:1/x",
        "http://user@127.0.0.1:1/x",
        "http://127.0.0.1:1/x#frag",
        "http://127.0.0.1:1/x?loginToken=t",
        "javascript:alert(1)",
        "//127.0.0.1:1/x",
    ] {
        assert_eq!(
            check_redirect(bad).unwrap_err().kind(),
            ErrorKind::InvalidInput,
            "{bad}"
        );
    }
}

#[test]
fn the_page_carries_the_redirect_as_one_encoded_parameter() {
    let redirect = check_redirect("http://127.0.0.1:4000/sso/n0nce").unwrap();
    let page = sso_page(&server(), None, &redirect).unwrap();
    assert_eq!(
        page,
        "https://matrix.example.invalid/_matrix/client/v3/login/sso/redirect?redirectUrl=http%3A%2F%2F127.0.0.1%3A4000%2Fsso%2Fn0nce"
    );
    let page = sso_page(&server(), Some("oidc-demo"), &redirect).unwrap();
    assert!(page.contains("/login/sso/redirect/oidc-demo?redirectUrl="));
    // A server under a path keeps its path.
    let base = Server::parse("https://example.invalid/mx/", SecurityPolicy::default()).unwrap();
    assert!(
        sso_page(&base, None, &redirect)
            .unwrap()
            .starts_with("https://example.invalid/mx/_matrix/client/v3/login/sso/redirect?")
    );
    for bad in ["a/b", "..", "a?b", "a b", ""] {
        assert!(sso_page(&server(), Some(bad), &redirect).is_err(), "{bad}");
    }
}

#[test]
fn the_token_is_taken_only_from_the_address_that_was_given() {
    let redirect = check_redirect("http://127.0.0.1:4000/sso/n0nce").unwrap();
    let t = login_token(
        "http://127.0.0.1:4000/sso/n0nce?loginToken=syt_a%2Bb",
        &redirect,
    )
    .unwrap();
    assert_eq!(t.expose(), "syt_a+b");
    for bad in [
        "http://127.0.0.1:4001/sso/n0nce?loginToken=t",
        "http://127.0.0.1:4000/sso/other?loginToken=t",
        "http://127.0.0.1:4000/sso/n0nce",
        "http://127.0.0.1:4000/sso/n0nce?loginToken=",
        "http://127.0.0.1:4000/sso/n0nce?loginToken=a&loginToken=b",
        "https://127.0.0.1:4000/sso/n0nce?loginToken=t",
        "http://evil.example.invalid:4000/sso/n0nce?loginToken=t",
        "http://u@127.0.0.1:4000/sso/n0nce?loginToken=t",
        "http://127.0.0.1:4000/sso/n0nce?loginToken=a%00b",
        "not an address",
        "",
    ] {
        assert!(login_token(bad, &redirect).is_err(), "{bad}");
    }
    let long = format!(
        "http://127.0.0.1:4000/sso/n0nce?loginToken={}",
        "a".repeat(5000)
    );
    assert!(login_token(&long, &redirect).is_err());
}

#[test]
fn the_token_never_shows_in_an_error() {
    let redirect = check_redirect("http://127.0.0.1:4000/sso/n0nce").unwrap();
    let e = login_token("http://127.0.0.1:9/x?loginToken=SECRETTOKEN", &redirect).unwrap_err();
    assert!(!e.message().contains("SECRETTOKEN"));
    assert!(!format!("{:?}", Secret::new("SECRETTOKEN")).contains("SECRETTOKEN"));
}
