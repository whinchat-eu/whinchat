// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

//! Downloading Teams' string resources against the local test server
//! (`src/test_support.rs)`: the locale chunks, the other bundles' tables and
//! the `WebView2` cabinet's ranges.

use super::*;
use crate::test_support::{MockServer, Reply};

const CDN: &str = "https://statics.teams.cdn.office.net/strings/";

/// Two MSZIP blocks, the second referring back into the first (the parse
/// tests' sample): "hello world, hello world, the downloads hub says
/// hello. " twice, then "the downloads hub says hello world again!".
fn cabinet() -> Vec<u8> {
    let hex = "0000000031007000434bcb48cdc9c95728cf2fca49d151c840e69464a42aa4e497e7e5e427a6142b649426291427561643d4e8a12a25411f00000000000f002900434bc3270b314121313d31334f1100";
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn row(source: &str, id: &str, args: &[&str]) -> IdRow {
    IdRow(
        source.into(),
        String::new(),
        id.into(),
        args.iter().map(std::string::ToString::to_string).collect(),
        None,
    )
}

fn extra(kind: &str, file: &str) -> ExtraSource {
    ExtraSource {
        base: CDN.into(),
        ids: false,
        kind: kind.into(),
        files: [("de-de".to_string(), file.to_string())]
            .into_iter()
            .collect(),
        parts: HashMap::new(),
    }
}

fn gzip(s: &str) -> Vec<u8> {
    use std::io::Write;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(s.as_bytes()).unwrap();
    gz.finish().unwrap()
}

#[tokio::test]
async fn a_catalogue_is_built_from_every_bundle() {
    let server = MockServer::start();
    let http = crate::auth::token_hosts::http_client();
    // Teams' own locale chunks, one of them gzipped as the CDN sends some.
    server.on("GET", &format!("{CDN}messaging-de.js"), |_| {
        Reply::text(
            200,
            r#"x({namespace:"messaging",locale:"de-de",translations:{kmkig6iv:"Senden fehlgeschlagen.",kwelcome:"Willkommen bei Microsoft Teams"}})"#,
        )
    });
    let calling =
        gzip(r#"y({namespace:"calling",locale:"de-de",translations:{"khello":"Hallo {{name}}"}})"#);
    server.on("GET", &format!("{CDN}calling-de.js"), move |_| {
        Reply::bytes(200, "application/javascript", calling.clone())
    });
    server.on("GET", &format!("{CDN}esm-de.js"), |_| {
        Reply::text(200, r#"const n={a:"Eins",b:{c:"Zwei"}};e.common=n;"#)
    });
    server.on("GET", &format!("{CDN}loc-de.js"), |_| {
        Reply::text(200, r#"t={loc:new a({"effects.graph":"Grafik"})}"#)
    });
    server.on("GET", &format!("{CDN}lpc-de.js"), |_| {
        Reply::text(
            200,
            r##"this.LivePersonaCardStrings.strings = {"#next":"Nächstes Profil"};"##,
        )
    });
    server.on("GET", &format!("{CDN}chunk-de.js"), |_| {
        Reply::text(
            200,
            r#"z({namespace:"events",locale:"de-de",translations:{ksize:"Größe '{0}'"}})"#,
        )
    });
    server.on("GET", &format!("{CDN}flat-de.json"), |_| {
        Reply::text(200, r#"{"cal":{"filter":"Nach '{0}' filtern"}}"#)
    });
    server.on("GET", &format!("{CDN}json-de.js"), |_| {
        Reply::text(200, r#"7680(f){f.exports=JSON.parse('{"a":"Kommentar"}')}"#)
    });
    // A bundle that won't download leaves its text in English.
    server.on("GET", &format!("{CDN}broken-de.js"), |_| Reply::status(404));

    let mut extras = HashMap::new();
    for (ns, kind, file) in [
        ("x.esm", "esm", "esm-de.js"),
        ("x.loc", "loc", "loc-de.js"),
        ("x.lpc", "lpc", "lpc-de.js"),
        ("x.chunk", "chunk", "chunk-de.js"),
        ("x.flat", "flatjson", "flat-de.json"),
        ("x.json", "", "json-de.js"),
        ("x.broken", "", "broken-de.js"),
    ] {
        extras.insert(ns.to_string(), extra(kind, file));
    }
    // A bundle without this language isn't asked.
    let mut other = extra("", "x.js");
    other.files = [("fr-fr".to_string(), "fr.js".to_string())]
        .into_iter()
        .collect();
    extras.insert("x.other".into(), other);
    let res = Resources {
        teams_version: "26304.1".into(),
        base: CDN.into(),
        files: [(
            "de-de".to_string(),
            vec!["messaging-de.js".to_string(), "calling-de.js".to_string()],
        )]
        .into_iter()
        .collect(),
        extra: extras,
    };
    let ids = vec![
        row("Failed to send.", "messaging:kmkig6iv", &[]),
        row("Welcome to OST", "messaging:kwelcome", &[]),
        row("Hello %1", "calling:khello", &["name"]),
        row("One", "x.esm:common.a", &[]),
        row("Two", "x.esm:common.b.c", &[]),
        row("Graph", "x.loc:effects.graph", &[]),
        row("Next profile", "x.lpc:#next", &[]),
        row("Size {0}", "x.chunk:ksize", &[]),
        row("Filter by '%1'", "x.flat:cal.filter", &["0"]),
        row("Comment", "x.json:a", &[]),
        row("Broken", "x.broken:a", &[]),
        row("Missing", "messaging:kmissing", &[]),
    ];
    let cat = fetch(&http, &res, &ids, "fp1", "de-de").await.unwrap();
    assert_eq!(cat["teamsVersion"], "26304.1");
    assert_eq!(cat["ids"], "fp1");
    assert_eq!(cat["locale"], "de-de");
    let s = &cat["strings"];
    assert_eq!(s["messaging:kmkig6iv"], "Senden fehlgeschlagen.");
    // OST's own name for the product.
    assert_eq!(s["messaging:kwelcome"], "Willkommen bei OST");
    assert_eq!(s["calling:khello"], "Hallo %1");
    assert_eq!(s["x.esm:common.a"], "Eins");
    assert_eq!(s["x.esm:common.b.c"], "Zwei");
    assert_eq!(s["x.loc:effects.graph"], "Grafik");
    assert_eq!(s["x.lpc:#next"], "Nächstes Profil");
    // Teams' own chunks are ICU already: their quotes stay quoting.
    assert_eq!(s["x.chunk:ksize"], "Größe {0}");
    // The other bundles' apostrophes are just apostrophes.
    assert_eq!(s["x.flat:cal.filter"], "Nach '%1' filtern");
    assert_eq!(s["x.json:a"], "Kommentar");
    assert!(s.get("x.broken:a").is_none());
    assert!(s.get("messaging:kmissing").is_none());
    let asked: Vec<String> = server.requests().iter().map(|r| r.url.clone()).collect();
    assert_eq!(asked.len(), 9, "{asked:?}");
    assert!(!asked.iter().any(|u| u.ends_with("fr.js")));
}

#[tokio::test]
async fn fetch_fails_without_this_languages_strings() {
    let server = MockServer::start();
    let http = crate::auth::token_hosts::http_client();
    let mut res = Resources {
        teams_version: "1".into(),
        base: CDN.into(),
        files: [("de-de".to_string(), vec!["a.js".to_string()])]
            .into_iter()
            .collect(),
        extra: HashMap::new(),
    };
    let ids = vec![row("Failed to send.", "messaging:kmkig6iv", &[])];
    let e = fetch(&http, &res, &ids, "fp", "xx-xx").await.unwrap_err();
    assert!(e.to_string().contains("no Teams strings for xx-xx"));
    assert!(server.requests().is_empty());
    // A chunk that won't download fails the language.
    server.on("GET", &format!("{CDN}a.js"), |_| Reply::status(503));
    assert!(fetch(&http, &res, &ids, "fp", "de-de").await.is_err());
    // One that holds none of OST's strings, too.
    server.on("GET", &format!("{CDN}a.js"), |_| {
        Reply::text(
            200,
            r#"x({namespace:"other",locale:"de-de",translations:{k:"v"}})"#,
        )
    });
    let e = fetch(&http, &res, &ids, "fp", "de-de").await.unwrap_err();
    assert!(e.to_string().contains("held none"), "{e}");
    // Text that isn't UTF-8 fails too.
    res.files.insert("de-de".into(), vec!["bin.js".into()]);
    server.on("GET", &format!("{CDN}bin.js"), |_| {
        Reply::bytes(200, "application/octet-stream", vec![0xff, 0xfe, 0x00])
    });
    assert!(fetch(&http, &res, &ids, "fp", "de-de").await.is_err());
}

fn cab_source(segments: Vec<(u64, u64, u64)>) -> ExtraSource {
    let mut res = HashMap::new();
    res.insert("hello".to_string(), (1000, 11));
    res.insert("hub".to_string(), (1000 + 112 + 4, 12));
    // Out of the inflated data, or before it: left out.
    res.insert("past".to_string(), (5000, 3));
    res.insert("before".to_string(), (10, 3));
    ExtraSource {
        base: format!("{CDN}runtime.cab"),
        ids: false,
        kind: "cabpak".into(),
        files: [("de-de".to_string(), "runtime.cab".to_string())]
            .into_iter()
            .collect(),
        parts: [("de-de".to_string(), CabPart { segments, res })]
            .into_iter()
            .collect(),
    }
}

#[tokio::test]
async fn the_downloads_panel_strings_come_from_cabinet_ranges() {
    let server = MockServer::start();
    let http = crate::auth::token_hosts::http_client();
    let cab = cabinet();
    let len = cab.len() as u64;
    let body = cab.clone();
    server.on("GET", &format!("{CDN}runtime.cab"), move |_| {
        Reply::bytes(206, "application/octet-stream", body.clone())
    });
    let src = cab_source(vec![(4000, 4000 + len, 1000)]);
    let got = cab_strings(&http, &src, "de-de").await.unwrap();
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got["hello"], "hello world");
    assert_eq!(got["hub"], "downloads hu");
    let sent = server.requests();
    assert_eq!(
        sent[0].header("range"),
        Some(format!("bytes=4000-{}", 4000 + len - 1).as_str())
    );

    // Through fetch: the cabinet's strings in the catalogue.
    let res = Resources {
        teams_version: "1".into(),
        base: CDN.into(),
        files: [("de-de".to_string(), vec!["m.js".to_string()])]
            .into_iter()
            .collect(),
        extra: [("x.edge".to_string(), src.clone())].into_iter().collect(),
    };
    server.on("GET", &format!("{CDN}m.js"), |_| {
        Reply::text(
            200,
            r#"x({namespace:"m",locale:"de-de",translations:{k:"v"}})"#,
        )
    });
    let ids = vec![row("Hello", "x.edge:hello", &[]), row("K", "m:k", &[])];
    let cat = fetch(&http, &res, &ids, "fp", "de-de").await.unwrap();
    assert_eq!(cat["strings"]["x.edge:hello"], "hello world");
}

#[tokio::test]
async fn cabinet_ranges_that_dont_come_back_whole_fail() {
    let server = MockServer::start();
    let http = crate::auth::token_hosts::http_client();
    let cab = cabinet();
    let len = cab.len() as u64;
    // No ranges for the language.
    let e = cab_strings(&http, &cab_source(vec![]), "fr-fr")
        .await
        .unwrap_err();
    assert!(e.to_string().contains("no ranges"));
    // A range that is empty or too big isn't asked for.
    for seg in [(10, 10, 0), (0, (8 << 20) + 1, 0)] {
        let e = cab_strings(&http, &cab_source(vec![seg]), "de-de")
            .await
            .unwrap_err();
        assert!(e.to_string().contains("bad range"), "{e}");
    }
    assert!(server.requests().is_empty());
    // The whole file instead of the range.
    let body = cab.clone();
    server.on("GET", &format!("{CDN}runtime.cab"), move |_| {
        Reply::bytes(200, "application/octet-stream", body.clone())
    });
    let e = cab_strings(&http, &cab_source(vec![(0, len, 0)]), "de-de")
        .await
        .unwrap_err();
    assert!(e.to_string().contains("no range reply"), "{e}");
    // A short range.
    let short = cab[..20].to_vec();
    server.on("GET", &format!("{CDN}runtime.cab"), move |_| {
        Reply::bytes(206, "application/octet-stream", short.clone())
    });
    let e = cab_strings(&http, &cab_source(vec![(0, len, 0)]), "de-de")
        .await
        .unwrap_err();
    assert!(e.to_string().contains("short range"), "{e}");
    // Not MSZIP.
    server.on("GET", &format!("{CDN}runtime.cab"), |_| {
        Reply::bytes(206, "application/octet-stream", vec![0u8; 16])
    });
    let e = cab_strings(&http, &cab_source(vec![(0, 16, 0)]), "de-de")
        .await
        .unwrap_err();
    assert!(e.to_string().contains("MSZIP"), "{e}");
    // A refusal.
    server.on("GET", &format!("{CDN}runtime.cab"), |_| Reply::status(416));
    assert!(
        cab_strings(&http, &cab_source(vec![(0, len, 0)]), "de-de")
            .await
            .is_err()
    );
}

#[test]
fn chunks_with_odd_shapes_are_read_as_far_as_they_go() {
    // A namespace without a locale is skipped; quoted and bare keys read.
    let mut s = Strings::new();
    parse_chunk(
        r#"a({namespace:"skip",translations:{k:"v"}}),b({namespace:"ns",locale:"de",translations:{'q':'eins', bare:`zwei`,
 n:"ä\x41\u{1F600}\n"}})"#,
        &mut s,
    );
    assert!(!s.contains_key("skip") || s["skip"].is_empty());
    assert_eq!(s["ns"]["q"], "eins");
    assert_eq!(s["ns"]["bare"], "zwei");
    assert_eq!(s["ns"]["n"], "äA😀\n");
    // A value that isn't a string ends the table.
    let mut s = Strings::new();
    parse_chunk(
        r#"{namespace:"n",locale:"de",translations:{a:"x",b:1}}"#,
        &mut s,
    );
    assert_eq!(s["n"].len(), 1);
    // A key without a colon ends it too.
    let mut s = Strings::new();
    parse_chunk(
        r#"{namespace:"n",locale:"de",translations:{a:"x","b"}"#,
        &mut s,
    );
    assert_eq!(s["n"]["a"], "x");
    // No translations at all.
    let mut s = Strings::new();
    parse_chunk(r#"{namespace:"n",locale:"de"}"#, &mut s);
    assert!(s.is_empty());
    // An unterminated string.
    let mut s = Strings::new();
    parse_chunk(r#"{namespace:"n",locale:"de",translations:{a:"x"#, &mut s);
    assert!(s["n"].is_empty());
}

#[test]
fn json_and_esm_tables_skip_what_isnt_theirs() {
    // Not a string after JSON.parse(, or not JSON: skipped.
    let m = parse_json_modules(
        r#"1(f){f.exports=JSON.parse(x)} 2(f){f.exports=JSON.parse('not json')} 3(f){f.exports=JSON.parse("{\"k\":\"v\"}")}"#,
        true,
    );
    assert_eq!(m.len(), 1);
    assert_eq!(m["3.k"], "v");
    // No module id before it: skipped when ids count.
    assert!(parse_json_modules(r#"f.exports=JSON.parse('{"k":"v"}')"#, true).is_empty());
    // Object literals: numbers, `!0` and template strings with
    // substitutions are skipped; nested objects kept.
    let m = parse_esm_tables(
        r#"const o={'s':"x",n:1,t:`a${b}`,u:`plain`,o:{p:"q"},b:!0};e.tab=o,x.y=z;"#,
    );
    assert_eq!(m["tab.s"], "x");
    assert_eq!(m["tab.u"], "plain");
    assert_eq!(m["tab.o.p"], "q");
    assert!(!m.contains_key("tab.t") && !m.contains_key("tab.n"));
    // A broken literal isn't one.
    assert!(parse_esm_tables(r"const o={a b};e.t=o;").is_empty());
    assert!(parse_loc_table("loc:new a(1)").is_empty());
    assert!(parse_loc_table("nothing").is_empty());
}
