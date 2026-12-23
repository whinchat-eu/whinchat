# TLS

All network connections of the app and of the backends Teams, Nextcloud Talk,
Matrix and Mattermost use rustls with the aws-lc-rs provider (Telegram's
connections belong to TDLib, which brings its own TLS). OpenSSL is no longer a
dependency of the app (`libssl-dev` is not needed to build it). The shared
setup is the crate `whinchat-tls`.

## What is offered

- TLS 1.3 is preferred; TLS 1.2 is the lowest version (rustls implements
  nothing older, so there is nothing to switch off).
- Key exchange: the post-quantum hybrid X25519MLKEM768 is the first choice,
  sent as a key share in the first flight together with X25519, so a server
  that has the hybrid picks it without a retry; X25519, secp256r1 and
  secp384r1 follow for servers that do not have it. (aws-lc-rs' default list
  with rustls' `prefer-post-quantum`; without it X25519 leads.)
- There is no setting that turns certificate or host name checks off.

## Trust store

The system's roots, through `rustls-platform-verifier`, which reads them with
`rustls-native-certs` on Linux and checks the chain with rustls-webpki. A
corporate CA that the administrator installed in the system store therefore
applies, which a bundled list such as `webpki-roots` would not do. The
bundled Mozilla list (`webpki-root-certs`) is in the dependency tree for
other platforms only and is not compiled on Linux (`deny.toml` has a
licence exception for it, CDLA-Permissive-2.0).

Roots of an organisation that are not in the system store can be added in
Settings, Network; they are added to the system's roots and checks stay on.
A proxy is used with `CONNECT`, so TLS stays end to end. See
[enterprise.md](enterprise.md).

## What a connection negotiated

`SecurityInfo` comes from the real connections, not from a probe of its own.

- HTTP (reqwest): the crypto provider is wrapped, so each key-exchange group
  reports the group and the TLS version it completes with. The guard's
  connector layer runs every new connection inside `whinchat_tls::observed`
  and gets the result before hyper writes anything. With `require_quantum_safe`
  the connection is refused right there when the group is not post-quantum or
  was not seen (fail closed). The latest result per host and port is kept by
  the account's guard.
- Matrix: the SDK is given a reqwest client built like the Talk backend's (the
  same connector layer, `no_redirect`, TLS 1.2 minimum), so `security()` and
  `require_quantum_safe` work on the SDK's own connections. A handshake-only
  connection answers `security()` before any request has gone out.
- WebSocket (Teams push channel): the TCP and TLS connection is made by the
  app itself, so the rustls connection is read directly
  (`negotiated_key_exchange_group()`, `protocol_version()`, cipher suite) and
  checked before the upgrade request is written.
- `security()` reports the latest real connection of the account's hosts. When
  a host has none yet, one connection that ends after its TLS handshake (no
  request) is made through the same connector and its result is kept.
- Behind an HTTP proxy (CONNECT) the tunnel carries the TLS session to the
  origin, so the origin's handshake is what is seen. A proxy that intercepts
  TLS ends the session itself: the app then negotiates with the proxy (its
  certificate must chain to a root in the system store) and reports that. The
  report does not say that the issuer is not the expected one; the certificate
  issuer is not compared.
- The cipher suite is part of the directly read connections (WebSocket) only;
  reqwest hides it, and the app does not display it.

## Tests

`whinchat_tls::test_server` (feature `test-server`, tests only) is a local
rustls server with its own certificate authority. Tests use servers that offer
only the hybrid, only classical groups, or only TLS 1.2, directly and through a
CONNECT proxy, with HTTP and WebSocket.

## Building

`aws-lc-sys` builds with the C compiler (gcc) and the prebuilt bindings; on
Ubuntu runners nothing beyond the usual build tools is needed (no cmake, clang,
Go or NASM on Linux x86-64). Packages: Arch needs `gcc` (already a makedepend).
