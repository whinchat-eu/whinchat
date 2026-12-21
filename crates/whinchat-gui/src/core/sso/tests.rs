use super::*;

const LONG: Duration = Duration::from_secs(20);

/// Sends `raw` to the listener's port and returns what came back.
async fn talk(port: u16, raw: &str) -> String {
    let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let _ = c.write_all(raw.as_bytes()).await;
    let mut out = String::new();
    let _ = tokio::time::timeout(LONG, c.read_to_string(&mut out)).await;
    out
}

fn port_of(l: &Loopback) -> u16 {
    l.port
}

fn path_of(l: &Loopback) -> String {
    l.redirect_url()
        .strip_prefix(&format!("http://127.0.0.1:{}", l.port))
        .unwrap()
        .to_string()
}

fn get(path: &str, port: u16) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")
}

#[tokio::test]
async fn one_good_request_ends_the_wait_with_the_address() {
    let l = Loopback::bind().await.unwrap();
    let (port, path) = (port_of(&l), path_of(&l));
    let wait = tokio::spawn(l.wait(LONG));
    let reply = talk(port, &get(&format!("{path}?loginToken=tok123"), port)).await;
    assert!(reply.starts_with("HTTP/1.1 200"));
    // The page holds no secret and tells the browser to keep the address private.
    assert!(!reply.contains("tok123"));
    assert!(reply.contains("Referrer-Policy: no-referrer"));
    assert!(reply.contains("default-src 'none'"));
    let address = wait.await.unwrap().unwrap();
    assert_eq!(
        address,
        format!("http://127.0.0.1:{port}{path}?loginToken=tok123")
    );
    // Nobody listens any more: a second request has nowhere to go.
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
}

#[tokio::test]
async fn a_wrong_state_is_turned_away_and_the_wait_goes_on() {
    let l = Loopback::bind().await.unwrap();
    let (port, path) = (port_of(&l), path_of(&l));
    let wait = tokio::spawn(l.wait(LONG));
    let bad = talk(port, &get("/sso/0000?loginToken=evil", port)).await;
    assert!(bad.starts_with("HTTP/1.1 404"));
    let other = talk(port, &get("/?loginToken=evil", port)).await;
    assert!(other.starts_with("HTTP/1.1 404"));
    let rebinding = talk(
        port,
        &format!("GET {path}?loginToken=evil HTTP/1.1\r\nHost: evil.example.invalid\r\n\r\n"),
    )
    .await;
    assert!(rebinding.starts_with("HTTP/1.1 404"));
    let ok = talk(port, &get(&format!("{path}?loginToken=good"), port)).await;
    assert!(ok.starts_with("HTTP/1.1 200"));
    let address = wait.await.unwrap().unwrap();
    assert!(address.ends_with("loginToken=good"));
}

#[tokio::test]
async fn no_request_means_a_timeout() {
    let l = Loopback::bind().await.unwrap();
    assert_eq!(
        l.wait(Duration::from_millis(100)).await,
        Err(Failure::Timeout)
    );
}

#[tokio::test]
async fn a_callback_without_a_token_ends_the_wait_as_denied() {
    let l = Loopback::bind().await.unwrap();
    let (port, path) = (port_of(&l), path_of(&l));
    let wait = tokio::spawn(l.wait(LONG));
    let reply = talk(port, &get(&path, port)).await;
    assert!(reply.starts_with("HTTP/1.1 200"));
    assert_eq!(wait.await.unwrap(), Err(Failure::Denied));
}

#[tokio::test]
async fn a_silent_connection_does_not_hold_up_the_callback() {
    let l = Loopback::bind().await.unwrap();
    let (port, path) = (port_of(&l), path_of(&l));
    let wait = tokio::spawn(l.wait(LONG));
    // Connections that send nothing are read with their own time limit, side by side: the
    // callback of the browser does not wait for them.
    let mut idle = Vec::new();
    for _ in 0..50 {
        idle.push(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    }
    let ok = tokio::time::timeout(
        READ_TIMEOUT / 2,
        talk(port, &get(&format!("{path}?loginToken=t"), port)),
    )
    .await
    .expect("answered while the others are still silent");
    assert!(ok.starts_with("HTTP/1.1 200"));
    assert!(wait.await.unwrap().is_ok());
}

#[tokio::test]
async fn probes_do_not_end_the_sign_in() {
    // A page in the browser or a local program can knock on the port as often as it likes
    // (any number of requests that are not the callback): the wait goes on until its time is out.
    let l = Loopback::bind().await.unwrap();
    let (port, path) = (port_of(&l), path_of(&l));
    let wait = tokio::spawn(l.wait(LONG));
    for i in 0..200 {
        let raw = match i % 4 {
            0 => get("/x", port),
            1 => get(&format!("/sso/{i}?loginToken=evil"), port),
            // A connection that is closed without a word.
            2 => {
                drop(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
                continue;
            }
            _ => "GARBAGE\r\n\r\n".to_string(),
        };
        let _ = talk(port, &raw).await;
    }
    let ok = talk(port, &get(&format!("{path}?loginToken=good"), port)).await;
    assert!(ok.starts_with("HTTP/1.1 200"));
    let address = wait.await.unwrap().unwrap();
    assert!(address.ends_with("loginToken=good"));
}

#[tokio::test]
async fn only_the_time_ends_a_wait_that_is_only_probed() {
    let l = Loopback::bind().await.unwrap();
    let port = port_of(&l);
    let wait = tokio::spawn(l.wait(Duration::from_millis(600)));
    for _ in 0..40 {
        let _ = talk(port, &get("/x", port)).await;
    }
    assert_eq!(wait.await.unwrap(), Err(Failure::Timeout));
}

#[tokio::test]
async fn an_oversized_head_is_not_buffered_without_end() {
    let l = Loopback::bind().await.unwrap();
    let (port, path) = (port_of(&l), path_of(&l));
    let wait = tokio::spawn(l.wait(LONG));
    let junk = format!("GET /{} HTTP/1.1\r\nHost: x", "a".repeat(20_000));
    let _ = talk(port, &junk).await;
    let ok = talk(port, &get(&format!("{path}?loginToken=t"), port)).await;
    assert!(ok.starts_with("HTTP/1.1 200"));
    assert!(wait.await.unwrap().is_ok());
}

#[tokio::test]
async fn two_listeners_have_two_ports_and_two_nonces() {
    let (a, b) = (
        Loopback::bind().await.unwrap(),
        Loopback::bind().await.unwrap(),
    );
    assert_ne!(a.port, b.port);
    assert_ne!(a.redirect_url(), b.redirect_url());
}
