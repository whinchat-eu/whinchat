//! The one upload: a single `POST` of the bytes the review showed, to the address the person
//! configured, after a click on "Send". Never in the background.
//!
//! The connection is made under the network settings and the policy like plugin HTTP and link
//! previews (`whinchat_plugin_net::Egress::connect`): the proxy of the settings when one applies,
//! `require_proxy` and `deny_hosts` honoured, a direct connection only to public addresses, and
//! only `https` on port 443. A target that fails these rules is [`UploadError::Network`] and
//! nothing is sent.
//!
//! Through the application's TLS stack (`whinchat-tls`: TLS 1.2 or newer, certificate check, no
//! switch that turns it off). No cookies, no redirects (a redirect would send the report on to a
//! server the person did not name), no credentials, a short time limit. The answer's body is not
//! read beyond a few bytes and is never shown.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use url::Url;

use crate::config::{UrlError, validate_upload_url};
use crate::model::MAX_REPORT_BYTES;

const TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const USER_AGENT: &str = "Whinchat-CrashReport";

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What went over the wire (for the connection log).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    pub host: String,
    pub bytes_out: u64,
    pub bytes_in: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadError {
    /// The address breaks the rules (see [`UrlError`]).
    Url(UrlError),
    /// The body is empty or larger than a report can be.
    Body,
    /// The server answered something other than success (2xx), or a redirect.
    Status(u16),
    /// No connection, no certificate, no answer.
    Network,
}

impl UploadError {
    /// The key of the text the dialog shows (`crash-send-error-<key>`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Url(_) => "url",
            Self::Body => "body",
            Self::Status(_) => "status",
            Self::Network => "network",
        }
    }
}

pub trait Uploader: Send + Sync {
    /// Posts `body` to `url` once.
    fn post<'a>(&'a self, url: &'a str, body: &'a [u8])
    -> BoxFuture<'a, Result<Sent, UploadError>>;
}

/// The real thing.
#[derive(Default)]
pub struct HttpsUploader {
    #[cfg(test)]
    pub(crate) test: Option<TestKnobs>,
}

/// Test builds only: the settings and the resolver the connection is made under, the test
/// authority as a trusted root and a fixed address for the name.
#[cfg(test)]
pub(crate) struct TestKnobs {
    pub ca_der: Vec<u8>,
    pub addr: std::net::SocketAddr,
    pub egress: whinchat_plugin_net::Egress,
    pub resolver: std::sync::Arc<dyn whinchat_plugin_net::Resolve>,
}

impl HttpsUploader {
    pub fn new() -> Self {
        Self::default()
    }

    /// `builder` prepared for `url` under the network settings of the process.
    async fn egress(
        &self,
        builder: reqwest::ClientBuilder,
        url: &Url,
    ) -> Result<(reqwest::ClientBuilder, whinchat_plugin_net::Via), UploadError> {
        #[cfg(test)]
        if let Some(k) = &self.test {
            return k
                .egress
                .connect(builder, url, &*k.resolver, &|ip| ip)
                .await
                .map_err(|_| UploadError::Network);
        }
        whinchat_plugin_net::Egress::current()
            .connect(builder, url, &whinchat_plugin_net::SystemResolver, &|ip| ip)
            .await
            .map_err(|_| UploadError::Network)
    }
}

impl Uploader for HttpsUploader {
    fn post<'a>(
        &'a self,
        url: &'a str,
        body: &'a [u8],
    ) -> BoxFuture<'a, Result<Sent, UploadError>> {
        Box::pin(async move {
            let url: Url = validate_upload_url(url).map_err(UploadError::Url)?;
            if body.is_empty() || body.len() > MAX_REPORT_BYTES {
                return Err(UploadError::Body);
            }
            let host = url.host_str().unwrap_or_default().to_string();
            whinchat_tls::install_default();
            let builder = reqwest::Client::builder()
                .https_only(true)
                .tls_version_min(reqwest::tls::Version::TLS_1_2)
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(USER_AGENT)
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(TOTAL_TIMEOUT)
                .pool_max_idle_per_host(0);
            // Proxy, policy and address checks (nothing is connected when they refuse).
            let (builder, _via) = self.egress(builder, &url).await?;
            #[cfg(test)]
            let builder = match &self.test {
                Some(k) => builder
                    .add_root_certificate(
                        reqwest::Certificate::from_der(&k.ca_der)
                            .map_err(|_| UploadError::Network)?,
                    )
                    .resolve(&host, k.addr),
                None => builder,
            };
            let client = builder.build().map_err(|_| UploadError::Network)?;
            let mut response = client
                .post(url)
                .header("Content-Type", "application/json")
                .body(body.to_vec())
                .send()
                .await
                .map_err(|_| UploadError::Network)?;
            let status = response.status().as_u16();
            // A few bytes of the answer are counted; none are kept.
            let mut bytes_in = 0u64;
            while bytes_in < 4096 {
                match response.chunk().await {
                    Ok(Some(c)) => bytes_in += c.len() as u64,
                    _ => break,
                }
            }
            if !(200..300).contains(&status) {
                return Err(UploadError::Status(status));
            }
            Ok(Sent {
                host,
                bytes_out: body.len() as u64,
                bytes_in,
            })
        })
    }
}

/// An uploader that records what it was asked and answers a fixed result (tests of the glue).
#[derive(Default)]
pub struct FakeUploader {
    pub posts: std::sync::Mutex<Vec<(String, Vec<u8>)>>,
    pub fail: Option<UploadError>,
}

impl Uploader for FakeUploader {
    fn post<'a>(
        &'a self,
        url: &'a str,
        body: &'a [u8],
    ) -> BoxFuture<'a, Result<Sent, UploadError>> {
        Box::pin(async move {
            let u = validate_upload_url(url).map_err(UploadError::Url)?;
            if let Some(f) = self.fail {
                return Err(f);
            }
            self.posts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((url.to_string(), body.to_vec()));
            Ok(Sent {
                host: u.host_str().unwrap_or_default().to_string(),
                bytes_out: body.len() as u64,
                bytes_in: 0,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use whinchat_tls::test_server::{Authority, Offer, rustls, server_config};

    use super::*;

    type Seen = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    /// A TLS server on 127.0.0.1 that records each request (head and body) and answers `status`.
    fn serve(status: &'static str, extra: &'static str) -> (std::net::SocketAddr, Vec<u8>, Seen) {
        let ca = Authority::new();
        let config = server_config(&ca, Offer::Everything);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen: Seen = Arc::default();
        let s2 = seen.clone();
        std::thread::spawn(move || {
            while let Ok((tcp, _)) = listener.accept() {
                let (config, seen) = (config.clone(), s2.clone());
                std::thread::spawn(move || {
                    let Ok(conn) = rustls::ServerConnection::new(config) else {
                        return;
                    };
                    let mut s = rustls::StreamOwned::new(conn, tcp);
                    let mut head = Vec::new();
                    let mut b = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if !s.read(&mut b).is_ok_and(|n| n == 1) {
                            return;
                        }
                        head.push(b[0]);
                    }
                    let head = String::from_utf8_lossy(&head).into_owned();
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    let mut body = vec![0u8; len];
                    if s.read_exact(&mut body).is_err() {
                        return;
                    }
                    seen.lock().unwrap().push((head, body));
                    let _ = s.write_all(format!("HTTP/1.1 {status}\r\ncontent-length: 2\r\nconnection: close\r\n{extra}\r\nok").as_bytes());
                    let _ = s.flush();
                    s.conn.send_close_notify();
                    let _ = s.flush();
                });
            }
        });
        (addr, ca.ca_der(), seen)
    }

    use whinchat_plugin_net::{Egress, Resolve};
    use whinchat_tls::netconf::{NetConf, ProxyMode};

    /// Knows a few names; a lookup of any other is an error. Counts the lookups.
    #[derive(Default)]
    struct Names {
        asked: Mutex<Vec<String>>,
    }

    impl Resolve for Names {
        fn resolve<'a>(
            &'a self,
            host: &'a str,
        ) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<std::net::IpAddr>>> + Send + 'a>>
        {
            self.asked.lock().unwrap().push(host.to_string());
            let found = match host {
                "crash.example.invalid" => Some("93.184.216.34"),
                "intranet.example.invalid" => Some("10.1.2.3"),
                _ => None,
            };
            Box::pin(async move {
                found
                    .map(|a| vec![a.parse().unwrap()])
                    .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
            })
        }
    }

    fn conf(proxy: ProxyMode, require_proxy: bool, deny: &[&str]) -> Egress {
        Egress::new(
            NetConf {
                proxy,
                require_proxy,
                ..NetConf::default()
            },
            None,
            deny.iter().map(|d| (*d).to_string()).collect(),
        )
    }

    fn uploader_under(
        addr: std::net::SocketAddr,
        ca_der: Vec<u8>,
        egress: Egress,
        names: Arc<Names>,
    ) -> HttpsUploader {
        HttpsUploader {
            test: Some(TestKnobs {
                ca_der,
                addr,
                egress,
                resolver: names,
            }),
        }
    }

    fn uploader(addr: std::net::SocketAddr, ca_der: Vec<u8>) -> HttpsUploader {
        uploader_under(
            addr,
            ca_der,
            conf(ProxyMode::Direct, false, &[]),
            Arc::default(),
        )
    }

    /// A proxy on loopback that records the first line of a request and hangs up.
    fn proxy() -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            while let Ok((mut s, _)) = listener.accept() {
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).is_ok_and(|n| n == 1) {
                    head.push(b[0]);
                }
                let text = String::from_utf8_lossy(&head).into_owned();
                log.lock()
                    .unwrap()
                    .push(text.lines().next().unwrap_or("").to_string());
            }
        });
        (url, seen)
    }

    #[tokio::test]
    async fn the_upload_follows_the_proxy_and_the_policy_of_the_network_settings() {
        let (addr, ca, seen) = serve("200 OK", "");
        let names = Arc::new(Names::default());
        let post = |egress: Egress| {
            let up = uploader_under(addr, ca.clone(), egress, names.clone());
            async move { up.post("https://crash.example.invalid/in", b"{}").await }
        };
        // A proxy in force: the report goes to the proxy (as `CONNECT name:443`), never direct,
        // and the name is not resolved here.
        let (url, proxied) = proxy();
        let manual = ProxyMode::Manual {
            url,
            no_proxy: String::new(),
            auth: false,
        };
        // (A dead proxy: the upload fails; the point is where it went.)
        assert!(post(conf(manual.clone(), true, &[])).await.is_err());
        assert_eq!(
            proxied.lock().unwrap().clone(),
            ["CONNECT crash.example.invalid:443 HTTP/1.1"]
        );
        // The policy wants a proxy and none applies; the host is denied; the setting is broken.
        for egress in [
            conf(ProxyMode::Direct, true, &[]),
            conf(ProxyMode::Direct, false, &["*.example.invalid"]),
            conf(ProxyMode::Blocked, false, &[]),
        ] {
            assert_eq!(post(egress).await.unwrap_err(), UploadError::Network);
        }
        assert!(names.asked.lock().unwrap().is_empty(), "no lookup");
        assert!(
            seen.lock().unwrap().is_empty(),
            "nothing reached the server"
        );
        // Nothing in the way: it arrives.
        post(conf(ProxyMode::Direct, false, &[])).await.unwrap();
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_upload_address_on_this_machine_or_network_is_refused() {
        let (addr, ca, seen) = serve("200 OK", "");
        let names = Arc::new(Names::default());
        let up = uploader_under(addr, ca, conf(ProxyMode::Direct, false, &[]), names.clone());
        for url in [
            "https://127.0.0.1/in",
            "https://[::1]/in",
            "https://intranet.example.invalid/in",
            "https://crash.example.invalid:8443/in",
            "https://localhost/in",
        ] {
            assert_eq!(
                up.post(url, b"{}").await.unwrap_err(),
                UploadError::Network,
                "{url}"
            );
        }
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn one_post_of_exactly_the_given_bytes() {
        let (addr, ca, seen) = serve("200 OK", "");
        let up = uploader(addr, ca);
        let body = br#"{"schema":1}"#;
        let sent = up
            .post("https://crash.example.invalid/in", body)
            .await
            .unwrap();
        assert_eq!(sent.host, "crash.example.invalid");
        assert_eq!(sent.bytes_out, body.len() as u64);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one request");
        let (head, got) = &seen[0];
        assert_eq!(got, body);
        assert!(head.starts_with("POST /in HTTP/1.1"), "{head}");
        let lower = head.to_ascii_lowercase();
        for h in ["cookie:", "authorization:", "referer:", "accept-language:"] {
            assert!(!lower.contains(h), "{h} in {head}");
        }
        assert!(lower.contains("content-type: application/json"));
    }

    #[tokio::test]
    async fn failures_are_typed_and_a_redirect_is_not_followed() {
        let (addr, ca, seen) = serve("302 Found", "location: https://other.example.invalid/\r\n");
        let up = uploader(addr, ca);
        assert_eq!(
            up.post("https://crash.example.invalid/in", b"{}")
                .await
                .unwrap_err(),
            UploadError::Status(302)
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
        let (addr, ca, _) = serve("500 Internal Server Error", "");
        assert_eq!(
            uploader(addr, ca)
                .post("https://crash.example.invalid/in", b"{}")
                .await
                .unwrap_err(),
            UploadError::Status(500)
        );
        // A server whose certificate the client does not trust (another authority).
        let (addr, _other_ca, _) = serve("200 OK", "");
        let up = uploader(addr, Authority::new().ca_der());
        assert_eq!(
            up.post("https://crash.example.invalid/in", b"{}")
                .await
                .unwrap_err(),
            UploadError::Network
        );
    }

    #[tokio::test]
    async fn bad_addresses_and_bodies_never_reach_the_network() {
        let up = HttpsUploader::new();
        for bad in [
            "http://crash.example.invalid/",
            "https://u:p@crash.example.invalid/",
            "javascript:alert(1)",
            "",
            "https://crash.example.invalid/?t=1",
        ] {
            assert!(
                matches!(up.post(bad, b"{}").await, Err(UploadError::Url(_))),
                "{bad}"
            );
        }
        assert_eq!(
            up.post("https://crash.example.invalid/", b"")
                .await
                .unwrap_err(),
            UploadError::Body
        );
        let big = vec![b'x'; MAX_REPORT_BYTES + 1];
        assert_eq!(
            up.post("https://crash.example.invalid/", &big)
                .await
                .unwrap_err(),
            UploadError::Body
        );
    }
}
