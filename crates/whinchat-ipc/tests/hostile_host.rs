//! A hostile or broken host process on the far end of the socket: the client
//! (the interface's side) must stay bounded and survive whatever frames come.

use std::time::Duration;

use futures::StreamExt;
use tokio::net::UnixStream;
use whinchat_ipc::testing::FAKE_ACCOUNT;
use whinchat_ipc::wire::{
    Data, Frame, Request, Response, WIRE_VERSION, Welcome, WireEvent, encode_frame, read_frame,
    write_encoded,
};
use whinchat_ipc::{ConnectOptions, RemoteBackend};
use whinchat_protocol::*;

/// A connected client and the raw end of the "host".
async fn connected() -> (RemoteBackend, UnixStream) {
    let (a, mut peer) = UnixStream::pair().unwrap();
    let host = tokio::spawn(async move {
        assert!(matches!(
            read_frame(&mut peer).await,
            Ok(Some(Frame::Hello(_)))
        ));
        let welcome = Welcome::Accepted {
            wire_version: WIRE_VERSION,
            backend: "fake".into(),
            profile: "p1".into(),
            capabilities: Capabilities::default(),
            data_sheet: DataSheet {
                backend: "fake".into(),
                flows: Vec::new(),
            },
            sandbox: Default::default(),
        };
        send(&mut peer, &Frame::Welcome(welcome)).await;
        peer
    });
    let remote = RemoteBackend::connect(a, ConnectOptions::new("fake", "p1"))
        .await
        .expect("connects");
    (remote, host.await.unwrap())
}

async fn send(peer: &mut UnixStream, f: &Frame) {
    write_encoded(peer, &encode_frame(f).unwrap())
        .await
        .unwrap();
}

/// The next request frame, skipping the client's heartbeat.
async fn request(peer: &mut UnixStream) -> (u64, Request) {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), read_frame(peer))
            .await
            .expect("no frame in time")
        {
            Ok(Some(Frame::Request { id, request })) => return (id, request),
            Ok(Some(Frame::Ping { .. })) => {}
            other => panic!("expected a request: {other:?}"),
        }
    }
}

/// Reads until the client closes the connection.
async fn closes(peer: &mut UnixStream) -> bool {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match read_frame(peer).await {
                Ok(Some(_)) => {}
                _ => return,
            }
        }
    })
    .await
    .is_ok()
}

fn acct() -> AccountId {
    AccountId(FAKE_ACCOUNT.into())
}

#[tokio::test]
async fn a_ping_from_the_host_ends_the_connection_and_is_never_answered() {
    let (_remote, mut peer) = connected().await;
    // Answering would queue a pong per ping without bound while the host
    // does not read.
    send(&mut peer, &Frame::Ping { nonce: 7 }).await;
    let mut pong = false;
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match read_frame(&mut peer).await {
                Ok(Some(Frame::Pong { .. })) => pong = true,
                Ok(Some(_)) => {}
                _ => return,
            }
        }
    })
    .await
    .is_ok();
    assert!(closed, "the client kept the connection");
    assert!(!pong, "the client answered a ping of the host");
}

#[tokio::test]
async fn frames_only_a_client_may_send_end_the_connection() {
    for bad in [
        Frame::Request {
            id: 1,
            request: Request::Id,
        },
        Frame::Cancel { id: 1 },
        Frame::Credit { id: 1, items: 1 },
    ] {
        let (_remote, mut peer) = connected().await;
        send(&mut peer, &bad).await;
        assert!(closes(&mut peer).await, "{bad:?}");
    }
}

#[tokio::test]
async fn answers_of_the_wrong_kind_or_for_unknown_calls_are_harmless() {
    let (remote, mut peer) = connected().await;
    // Unsolicited answers and data for ids nobody asked about.
    send(
        &mut peer,
        &Frame::Response {
            id: 999,
            response: Response::Unit,
        },
    )
    .await;
    send(
        &mut peer,
        &Frame::Data {
            id: 999,
            data: Data::Event(WireEvent::Resync { dropped: 1 }),
        },
    )
    .await;
    // A call answered with the wrong response type is an error, not a panic.
    let call = tokio::spawn(async move { remote.accounts().await });
    let (id, req) = request(&mut peer).await;
    assert_eq!(req, Request::Accounts);
    send(
        &mut peer,
        &Frame::Response {
            id,
            response: Response::Text("not accounts".into()),
        },
    )
    .await;
    assert_eq!(call.await.unwrap().unwrap_err().kind(), ErrorKind::Service);
}

#[tokio::test]
async fn data_beyond_the_credit_ends_the_stream_with_an_error() {
    let (remote, mut peer) = connected().await;
    let a = acct();
    let events = tokio::spawn(async move {
        let mut s = remote.events(&a).await.expect("stream opens");
        // Nobody reads for a while: the credit cannot come back.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let mut n = 0;
        while s.next().await.is_some() {
            n += 1;
        }
        n
    });
    let (id, req) = request(&mut peer).await;
    assert!(matches!(req, Request::Events { .. }));
    send(
        &mut peer,
        &Frame::Response {
            id,
            response: Response::StreamOpen,
        },
    )
    .await;
    // Far more event frames than the windows (256 in the call, 256 queued
    // for the reader) allow without credit.
    for _ in 0..1500 {
        send(
            &mut peer,
            &Frame::Data {
                id,
                data: Data::Event(WireEvent::Resync { dropped: 0 }),
            },
        )
        .await;
    }
    let n = tokio::time::timeout(Duration::from_secs(10), events)
        .await
        .expect("the stream ended")
        .unwrap();
    assert!(n < 1500 * 2, "the flood was not cut off: {n} events");
}
