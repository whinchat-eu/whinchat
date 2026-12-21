//! The loopback listener of a single sign-on in the browser.
//!
//! The homeserver's sign-in page ends by sending the browser to an address
//! the program gave it. That address is on this machine: `127.0.0.1`, a port
//! the system picked, and a random nonce in the path. This module listens on
//! it, takes exactly one good request, answers it with a page that holds no
//! secret, and stops listening. It lives in the interface process, not in the
//! backend: the backend's sandbox has no listening sockets.
//!
//! Anything on this machine, and any web page in the browser, can knock on a
//! loopback port. Every connection is therefore read on its own task with its own
//! time limit, a request that is not the callback only gets a `404`, and nothing
//! but the overall time (and a good callback) ends the wait: probing can neither
//! cancel the sign-in nor keep the browser's callback waiting in a queue.

mod request;

pub use request::{MAX_HEAD, Verdict, judge};

use std::io;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};

/// How long one connection may take to send its head.
const READ_TIMEOUT: Duration = Duration::from_secs(3);
/// The most connections served at the same time; more are closed at once.
const MAX_OPEN: usize = 256;

/// Why no callback came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The time ran out.
    Timeout,
    /// The callback came without a token.
    Denied,
    /// The listener broke.
    Broken,
}

/// A bound listener that waits for one callback.
pub struct Loopback {
    listener: TcpListener,
    port: u16,
    nonce: String,
}

impl Loopback {
    /// Binds `127.0.0.1` on a port the system picks.
    pub async fn bind() -> io::Result<Self> {
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).map_err(|_| io::Error::other("no randomness"))?;
        let nonce = raw.iter().fold(String::new(), |mut s, b| {
            s.push_str(&format!("{b:02x}"));
            s
        });
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        Ok(Self {
            listener,
            port,
            nonce,
        })
    }

    /// The address the homeserver sends the browser to.
    #[must_use]
    pub fn redirect_url(&self) -> String {
        format!("http://127.0.0.1:{}/sso/{}", self.port, self.nonce)
    }

    /// Waits for the callback and returns the address the browser arrived at
    /// (it holds the login token: pass it on, never log it). Consumes the
    /// listener: after the first good request nothing listens any more.
    pub async fn wait(self, timeout: Duration) -> Result<String, Failure> {
        tokio::time::timeout(timeout, self.accept_loop())
            .await
            .unwrap_or(Err(Failure::Timeout))
    }

    async fn accept_loop(&self) -> Result<String, Failure> {
        let (done_tx, mut done_rx) = mpsc::unbounded_channel();
        let slots = Arc::new(Semaphore::new(MAX_OPEN));
        loop {
            tokio::select! {
                // The first connection that is the callback (or a callback without a token).
                Some(done) = done_rx.recv() => return done,
                accepted = self.listener.accept() => {
                    let conn = match accepted {
                        Ok((conn, _)) => conn,
                        // The peer went away before it was taken.
                        Err(e) if matches!(
                            e.kind(),
                            io::ErrorKind::ConnectionAborted
                                | io::ErrorKind::ConnectionReset
                                | io::ErrorKind::Interrupted
                        ) => continue,
                        Err(_) => return Err(Failure::Broken),
                    };
                    let Ok(slot) = slots.clone().try_acquire_owned() else {
                        continue; // too many at once: this one is closed
                    };
                    let (port, nonce, done) = (self.port, self.nonce.clone(), done_tx.clone());
                    tokio::spawn(async move {
                        let _slot = slot;
                        if let Some(result) = serve(conn, port, &nonce).await {
                            let _ = done.send(result);
                        }
                    });
                }
            }
        }
    }
}

/// One connection: its head is read (within [`READ_TIMEOUT`]) and judged. `Some` ends the
/// wait: the callback, or a callback that carries no token. Anything else gets a `404`.
async fn serve(mut conn: TcpStream, port: u16, nonce: &str) -> Option<Result<String, Failure>> {
    let verdict = match tokio::time::timeout(READ_TIMEOUT, read_head(&mut conn)).await {
        Ok(Some(head)) => judge(&head, port, nonce),
        _ => Verdict::Reject,
    };
    match verdict {
        Verdict::Callback(address) => {
            respond(&mut conn, 200, DONE_PAGE).await;
            Some(Ok(address))
        }
        Verdict::Denied => {
            respond(&mut conn, 200, DENIED_PAGE).await;
            Some(Err(Failure::Denied))
        }
        Verdict::Reject => {
            respond(&mut conn, 404, "").await;
            None
        }
    }
}

/// The request head: the bytes up to the empty line, at most [`MAX_HEAD`].
async fn read_head(conn: &mut TcpStream) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = conn.read(&mut buf).await.ok()?;
        if n == 0 {
            return None;
        }
        head.extend_from_slice(&buf[..n]);
        if let Some(end) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            head.truncate(end + 4);
            return Some(head);
        }
        if head.len() > MAX_HEAD {
            return None;
        }
    }
}

// The pages hold no secret and load nothing: a strict policy and no
// referrer, because the address of this page holds the login token.
const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Whinchat</title>\
<p>You are signed in. You can close this tab and return to Whinchat.</p>";
const DENIED_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Whinchat</title>\
<p>The sign-in was not completed. You can close this tab and try again in Whinchat.</p>";

async fn respond(conn: &mut TcpStream, status: u16, body: &str) {
    let reason = if status == 200 { "OK" } else { "Not Found" };
    let reply = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
Content-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
Content-Security-Policy: default-src 'none'; style-src 'none'; frame-ancestors 'none'\r\n\
X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = tokio::time::timeout(READ_TIMEOUT, async {
        let _ = conn.write_all(reply.as_bytes()).await;
        let _ = conn.shutdown().await;
    })
    .await;
}

#[cfg(test)]
mod tests;
