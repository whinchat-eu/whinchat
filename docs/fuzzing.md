# Fuzzing

The parsers that read data from outside (a service's answers, pushed
frames, files on disk, addresses) are fuzzed with
[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) (libFuzzer with
AddressSanitizer). The fuzz crate is `fuzz/`. It has its own `Cargo.toml`
with an empty `[workspace]` table, so it is **not** a member of the main
workspace: `cargo build --workspace --locked` never builds it, and it has
its own committed `fuzz/Cargo.lock`.

## Run

One-time set-up (user area, no root needed):

```sh
rustup toolchain install nightly --profile minimal
cargo install cargo-fuzz --locked
```

System packages as for the normal build (`pkg-config`, `libssl-dev`,
`libdbus-1-dev`); Qt is not needed (see `gui_*` below).

From the repository root:

```sh
cargo +nightly fuzz list                       # the targets
cargo +nightly fuzz build                      # all of them
mkdir -p fuzz/corpus/html_safe
cargo +nightly fuzz run html_safe fuzz/corpus/html_safe fuzz/seeds/html_safe -- \
    -max_total_time=600 -max_len=16384 -timeout=10 -rss_limit_mb=2048
```

New inputs go to the first directory (the working corpus), the seeds are
only read. A finding is written to `fuzz/artifacts/<target>/`; replay it with

```sh
cargo +nightly fuzz run html_safe fuzz/artifacts/html_safe/crash-<hash>
```

Fix the cause in the production code (the smallest change) and keep the input
as a regression test in the crate that parses the bytes: a unit test with the
input inline, or a file under `tests/data`. Name the artifact's hash in a
comment of the test.

Cargo-fuzz builds with `--cfg fuzzing`, `debug-assertions` and overflow
checks on, so an arithmetic overflow that wraps silently in a release build
is a finding here.

## Layout

| Path | What |
| --- | --- |
| `fuzz/fuzz_targets/<target>.rs` | One file per target. |
| `fuzz/seeds/<target>/` | Seed corpus, committed. Synthetic samples only (example.invalid, demo names); never real data. |
| `fuzz/corpus/` | The grown working corpus; ignored by git. |
| `fuzz/artifacts/` | Crashes, timeouts and out-of-memory inputs; ignored by git. |
| `fuzz/src/lib.rs` | Helpers, and the front end's file readers (see below). |

CI (`fuzz-smoke` in `.github/workflows/ci.yml`) builds the fuzz crate and runs
every target for 30 seconds from its seeds on each push and pull request. A
finding fails that job only; the job is `continue-on-error`, so it does not
block a release. The long runs (10 minutes per target, every night) are `.github/workflows/fuzz-nightly.yml`: a
matrix of all targets, three at a time, with the corpus kept in the Actions cache and crashing
inputs uploaded as artifacts (`fuzz-artifacts-<target>`); nothing is committed. Start it by
hand with `workflow_dispatch` (seconds and a single target can be given).

## Hooks into private parsers

A parser that is private gets a small public entry in a `fuzzing` module
that exists only under `#[cfg(fuzzing)]` (set by cargo-fuzz, never by a normal
build), marked `#[doc(hidden)]`, for example
`whinchat_backend_corp::trouter::fuzzing`, `net::fuzzing`,
`api::messages::fuzzing`, `whinchat_backend_selfhosted::fuzzing` and
`whinchat_protocol::filename::fuzzing` (target `filename_sanitize`: the file name
sanitiser, the unique-name helper, the content check and the download guard). There is
no Cargo feature for it and no change to a shipped binary. The workspace
lint config lists `cfg(fuzzing)` as a known cfg.

The Qt front end cannot be built without Qt. Its three file readers
(`core/store.rs`, `core/traffic.rs`, `core/settings.rs`, with `fsutil.rs`) have
no other dependency, so the fuzz crate compiles them from their source files
with `#[path]` (`fuzz/src/lib.rs`): the fuzzers run the real code.

## Add a target

1. If the parser is private, add an entry to the `fuzzing` module of its
   crate (or a new one next to the parser, under `#[cfg(fuzzing)]`).
2. Create `fuzz/fuzz_targets/<name>.rs` with `fuzz_target!(|data: &[u8]| { .. })`.
   Call the parser; where there is an invariant (output is inert, a value
   writes out and reads back the same, a bound holds) assert it.
3. Add a `[[bin]]` entry for it to `fuzz/Cargo.toml`.
4. Put a few synthetic seeds in `fuzz/seeds/<name>/`.
5. Run it for ten minutes, fix what it finds, add the target to the list below.

## Targets

| Target | What it feeds |
| --- | --- |
| `html_safe` | The html5ever sanitiser of the corp backend (`html_safe`: message and card HTML, text extraction, link check); the output must hold no script or iframe. |
| `messages_html` | The message body parsers that read HTML as text (`api::messages`: sanitiser with mentions and pictures, quotes, forwards, media, emoticons, recordings, swift cards, edit form). |
| `teams_message` | Teams message JSON into the model (`message_view` and what it calls: events, cards, recaps, reactions, suggested actions); also the input as the content of each message type. |
| `trouter_frame` | Trouter socket text: `3:::` data frames (plain, object, gzip + base64 bodies, `cp`/`gp` wrappers, call events), `5:` event frames, the negotiate reply and the socket address check. |
| `guard_target` | What the connection guard decides from an address: the connector's printed target, URLs and public IP check, scheme/host against the data sheet, the token host lists and the redirect rules. |
| `contact_url` | Contact records and candidates, link-unfurl apps and cards, URL previews, reader text of cards, phone numbers and URL helpers. |
| `conversation_page` | The page cursor and the title search of the conversation list (`whinchat_protocol::paging`): any cursor is a page or `InvalidInput`, a page keeps to its bound and its next cursor moves forward. |
| `protocol_serde` | The wire types as untrusted JSON (`Event`, `Message`, `Capabilities`, `DataSheet`, accounts, conversations, security and privacy types, errors); a value that reads must write and read back the same. |
| `gui_store` | The front end's account store file. |
| `gui_traffic` | The front end's traffic log file (JSON lines). |
| `gui_settings` | The front end's settings file. |
| `gui_windows` | The list of chat windows (positions and what was open) in the settings file. |
| `update_release_json` | The update check's reading of the GitHub releases answer (`core/update_parse.rs`): versions and `newest_above`. The offered version must be above the running one, a stable build is never offered a pre-release, and the link stays on the project's release pages. |
| `cache_segment` | A segment file of the encrypted message cache under a fixed key: header and frame parsing, authentication failures, replay and cut-off frames; plus a well-formed segment made from the input, which must read back with no bad frame. |
| `search_query` | The global search (`core/cache/{text,filters,index}.rs`): the query text and the filters JSON of the interface (people, dates, attachment kind, accounts, area) over a small fixed index; the result stays within its limit, no filter widens it, a snippet holds no markup of its own. |
| `age_import` | The encrypted settings file (`core/agefile.rs`, `core/backup.rs`): the age header parser, `decrypt` under a small work limit (a hostile work factor is refused before key work), the seal and open round trip, one flipped bit never opens, and the settings reader for plain and sealed input. |
| `decoder_voice` | The voice-message decoder (`whinchat-decoder`, `ogg.rs` and `voice.rs`): any bytes as an Ogg file, and any bytes as Opus packets in well-formed Ogg pages. Never a panic; the limits (300 s, 24 kHz, 64 bars) and the length that the answer claims hold. |
| `decoder_qr` | The QR reader of the decoder process (`whinchat-decoder`, `qr.rs`): any bytes as a grey picture of any width and as a picture file. Never a panic; a wrong length is refused; a text that comes out is at most 512 bytes of UTF-8 without control characters. Seeds: a key code and an MLS safety-number code as PNG. |
| `decoder_png_filter` | The chunk filter of the decoder process that drops text, profile and animation chunks of a PNG before the PNG library: any bytes; never larger than the input, and the output filters to itself. |
| `gui_alarm_focus` | The alarm and focus preferences of the settings file (`core/alarm.rs`, `core/focus.rs`) and the alarm matching: limits hold, a round trip changes nothing, matching a text never fails. |
| `gui_comfort` | The comfort lists of the settings file (`core/comfort.rs`): emoji used last, mutes with an end time, conversations marked as unread. Limits hold, a round trip changes nothing, expiry at any time never fails and leaves nothing expired. |
| `contact_book` | The contact book bytes (`core/contacts/book.rs`, `suggest.rs`): reading never fails, a read book writes and reads back the same, suggestions stay within their limit. |
| `tracker_links` | The tracker remover for links (`core/tracker.rs`) with the built-in and a generated list: no panic, the result is never longer, cleaning twice equals once, an unwrapped target is http(s); the rich-text rewriter; and the reader of the lock choices file (`core/privprefs.rs`), whose values must be valid for any JSON. |
| `talk_signaling` | The call signaling of the Nextcloud Talk backend: signaling settings (STUN/TURN, signaling server address), the call list, the pull answer of the internal signaling and the frames of the signaling server's WebSocket (offers, answers, candidates, room events). |
| `talk_json` | The Nextcloud Talk decoders: OCS answers (rooms, chat history, polls and their messages, login flow, user data), the server address and the profile file. |
| `teams_mentions` | The Teams mention markup: composing a message body with mentions (escaping, ranges, the `mentions` property) and reading `<span itemtype="…Mention">` / `<at>` marks back. The composed body must hold nothing but its own markup. |
| `ical_parse` | The iCalendar reader of the Nextcloud calendar (`ical`: unfolding, parameters, zones, recurrence expansion within a range) and the object writer. |
| `ical_generate` | The writer of the CalDAV calendar objects: an event made from the input (title, place and marker as any text, all-day or timed) is written and read back; the object must hold exactly that one event, as the writer keeps it, and no property or event made from the text. |
| `caldav_multistatus` | The WebDAV `multistatus` reader of the CalDAV client (`dav_xml`), including documents with a DOCTYPE that must be refused. |
| `plugin_manifest` | The plugin manifest (validation, consistency of permissions and hosts), the permission file and the answer a GIF plugin returns. |
| `plugin_ipc_frame` | The frames between the interface and a plugin process, both directions (the process reads requests, the interface reads answers of a process that may be compromised); what decodes encodes again to the same value. |
| `preview_page` | The link-preview parsers: the decoder's HTML head reader (strings plain and capped, a picture address only `https`, relative ones resolved, `javascript:`/`data:` never), the picture path, and the URL rules of the open fetch for link previews (`check_open_url`, `next_hop_open`). |
| `crashreport_scrub` | The cleaners of opt-in crash reports (`whinchat_crashreport::scrub`): log lines and tails (no `@`, plain and capped), the place of a panic, backtrace frames, exit status text, short texts, and the check of the upload address (https only, no credentials, query or fragment). |
| `plugin_net` | What decides where a plugin's request may go: the URL and host matcher, the parser of a redirect's `Location`, and the address classifier (IPv6 forms that embed an IPv4 address are as public as that address). |
| `plugin_host_api` | The plugin host API: the URL check, and `http_get` called from a probe module with attacker chosen pointers, lengths, call counts and provider answers. |
| `ai_registry` | The registry of translation models (`whinchat_ai::registry`) and the checked download address: one bad entry rejects the file, every URL stays on one https host without credentials or port, SHA-256 values are 64 lower-case hex digits, sizes stay within the caps, and the generated engine configuration names only the listed files. |
| `ai_summary_json` | The answer of the model server (OpenAI style `chat/completions`): any bytes give a typed error or plain text without control characters within the length cap; and the request built from messages (valid JSON of the fixed shape, each message quoted as data and unable to close its own quote, counts and limits kept). |
| `ai_endpoint` | The address of the summary server and its classification: loopback, own network (only with the confirmation) or refused; any text. Public, unspecified and multicast addresses and credentials, queries and paths are never accepted. |
| `ai_settings` | The settings file of the local AI features: any bytes give bounded settings that write and read back the same; a feature is on only for a plain `true`. |
| `translate_frame` | The frames between the interface and the sandboxed translation worker, both directions (the answer comes from a process that may be compromised): any bytes; what decodes encodes again to the same value; the size limits hold. |
| `matrix_events` | What the Matrix backend parses itself: events as a homeserver sends them (messages, edits, redactions, reactions, media, mentions, pinned events, threads, polls with votes and ends, undecryptable events, sync-like objects), applied twice to one timeline (the second time changes nothing), the text helpers (reply fallback, mentions, previews, the content of an edit), the homeserver address, the profile file and the stored sign-in. |
| `matrix_call_events` | The one-to-one calls of the Matrix backend (`call.rs`): `m.call.*` events as a room delivers them (invite, answer, candidates, hangup, reject, select_answer, negotiate, hostile versions, ids, lifetimes and members), the MatrixRTC member events that only give a hint, mixed with the person's own moves (accept, answer, candidates, hangup, start); the first byte chooses the room's facts (members, encryption, own id). Invariants: at most 8 calls, every event for the interface is within its bounds, every event sent speaks version 1; the answer of `/voip/turnServer` gives bounded ICE servers. |
| `mm_events` | What the Mattermost backend parses itself: the frames of the WebSocket (posts, edits, deletions, reactions, typing, status, read state) and what they make of a post (a deleted post shows no text), the answers of the REST API (post lists in order, channels with members, users, files, error objects), the texts of its writers and finders (mentions stay inside the text, emoji names, the second factor, the text sent), the server address (an address that parses prints and parses again to the same server) and the stored sign-in (never printed with its token). `crates/whinchat-backend-teamserver/src/fuzz_tests.rs` runs the seeds and hostile inputs in the normal tests. |
| `matrix_sso` | What the Matrix backend reads for single sign-on and spaces: the answer of `/login` (at most 32 providers, ids usable as one path segment, names without control characters), the answer of `/hierarchy` and the `m.space.child` / `m.space.parent` events (ids and servers checked, counts capped), and the address the browser comes back to (a token only from exactly the loopback address given to the server, exactly once; an address with a blank or a control character is refused, because the URL parser would drop tabs and line breaks silently). `seeds/matrix_sso/tabs_inside_host.txt` is a crash this target found. |
| `gui_sso_request` | The request head the loopback listener of a single sign-on judges (`core/sso/request.rs`): only a `GET` of the exact path with the exact `Host` header and a token is a callback, and a callback address always names the loopback port and the nonce. |
| `markdown_render` | The Markdown reader of messages (`core/markdown.rs`) and the mention resolver (`core/mention.rs`): any text, with mention ranges that may be wrong, must give rich text with only the allowed tags, only `http(s)` links without user info or blanks, balanced tags, escaped text, and ranges that stay inside the text. |
| `telegram_updates` | The Telegram decoders: the JSON objects TDLib sends (updates, messages, chats, reactions, polls, errors, authorization states, formatted text with mention ranges, which must stay inside the text) the cleaners for typed phone numbers, codes and password hints, the proxy request made from an address, and with the UTF-16 offset mapping round trip. |
| `richtext_parse` | The rich text model of the protocol (`richtext`): the composer syntax, the HTML reader for received messages, the degradation for any set of capabilities and the HTML writers. No panic; every link of a document is `http`, `https` or `mailto` and passes the address check; a degraded document holds nothing the service cannot show; written HTML holds no script or frame and only `http`, `https` or `mailto` addresses. |
| `policy_parse` | One organisation policy file (`whinchat-policy`): the strict TOML reader, then the merge of the result and every question the core asks (account, backend and server checks, locked settings, retention, plugins). Any bytes: never a panic. |
| `media_ipc` | The pipe of the sandboxed media process (`whinchat_media::frame`), both directions: any bytes as a command or an event, and as a stream of frames cut at any place. What decodes validates and encodes again to the same value; the length limit holds before anything is buffered; trailing bytes are refused. |
| `media_sdp` | The validator of a peer's SDP and ICE candidates (`whinchat_media::sdp`) and the ICE server address check: any text. Never a panic; what passes has a DTLS fingerprint, only `UDP/TLS/RTP/SAVPF`, no key material, bounded counts, no loopback, link-local, multicast, unspecified or host-name candidate address; the sanitised output passes the validator again. |
| `media_net_recv` | A running engine of the media process (`whinchat_media::WebRtcEngine` behind its `MediaServer`) fed arbitrary datagrams on its socket, from the peer's address, a stranger's and the peer's address with another port, with media frames and clock steps in between. Two modes: the call is still checking routes (the STUN, DTLS and RTP parsers meet the bytes first) or two engines were connected first (SRTP, RTCP, SCTP and Opus meet them too; the handshake uses fresh keys, so a run is not exactly repeatable). Never a panic, every event passes `Event::validate`, no datagram out that is empty, over the limit or on a socket nobody opened, and the session can be closed. |
| `media_video` | The video path of the media process after SRTP: str0m's RTP depacketizers (its own fuzz entry `_internal_test_exports::fuzz::depack`, VP8 among the codecs) and, as whole frames with gaps and clock steps, our checks and the VP8 decoder (`whinchat_media::video::VideoReceiver`). Never a panic; a picture that comes out has even sides within the limits and exactly the bytes of its I420 size. Seeds: a real stream of our encoder, with and without a gap. |
| `stun_turn_parse` | The STUN and TURN parser and client (`whinchat_stun`): any bytes as one message, as a stream cut anywhere (`StreamDecoder`), and as the attributes of a signed response to the client's own `Allocate`, `CreatePermission` and `ChannelBind` requests (so the state machine runs past the transaction check). Never a panic or an unbounded buffer; a parsed message rebuilds and parses again. |
| `net_settings` | The network settings: the certificate loader (`netconf::parse_ca_pem`: private keys, caps, junk between blocks) and the fingerprints, the proxy address and `NO_PROXY` checks, and the options a host is started with (what `to_options` writes must read back to the same roots). |
| `proxy_route` | What lets a connection go through a proxy: the host and URL classifier (`check_host`, `check_target`: no address in any spelling, no internal name, no address embedded in a name, `https` on 443 without a login), the policy deny list and the `NO_PROXY` matcher. Any text; what passes is a plain DNS name and stays accepted when checked again. |
| `text_utils` | Log redaction, percent escapes, picture rewriting and time stamp parsing of the corp backend. |
| `rules_json` | The message rules (`core/rules.rs`): the rules file and one rule of the editor as untrusted JSON. What is read stays within the bounds (rules, conditions, values), what is written reads back as the same rules without a warning, and evaluating them on any text finishes (no pattern language). |
| `layout_journal` | The journal of the move to one folder per profile (`layout`): text that a damaged or planted file could hold. What parses names only relative paths without `..`, only under the backend's own folders, and writes back to the same journal. |
| `quick_snippet` | The text snippets of quick access (`core/quick/snippet.rs`): the template as any text with a name and an abbreviation, the expander (output within its bound, braces that were not in the template never appear), the checks (a checked abbreviation checks again unchanged) and the import file as any bytes (what it reads passes the checks, abbreviations included) with an export that must read back the same. |
| `quick_fuzzy` | The fuzzy matcher of the command palette (`core/quick/fuzzy.rs`): any query against any text; it never panics and a text matches itself. |
| `quick_data` | The quick-access lists (`core/quick/data.rs`) as read from the sealed file: any JSON, cut to its limits (the limits hold, every abbreviation of a snippet passes its check and is unique, a second cut changes nothing) and used by the list functions. |
| `pgp_armor` | The detector of OpenPGP messages in chat text (`whinchat_pgp::armor`): the blocks lie inside the text on character boundaries, at most four, and the canonical form of a block reads back as the same single block. |
| `mls_wire` | The MLS wire format and session (`whinchat_mls`, docs/mls.md): any text as a wire message reads back the same after encoding; any bytes as an invitation, acceptance, message, decline or end fed into an active session never panic, give texts within the limit, and leave a session that can be started again. |
| `pgp_message` | Reading an OpenPGP message with a throwaway key list: any bytes inside an armor frame, any text, and a valid message with bytes replaced by the input. Nothing panics and the plaintext stays within its cap. |
| `pgp_keys` | Keys from outside: key files and pasted text (binary and armored), the answers of Web Key Directory and key server lookups, the stored key list, fingerprints, addresses and server addresses (only https, or http for this computer, no credentials). |
| `pgp_agent` | What the GnuPG agent sends: Assuan lines (including binary data lines) and canonical S-expressions, which write out and read back the same. |
| `key_import` | The key payload of the QR code and of pasted verification text (`whinchat_pgp::payload`) and revocation certificates (`Keyring::apply_revocation`): any bytes. No panic; a payload that parses has a 40 or 64 digit fingerprint and a bounded name, and writes out and parses again as the same payload; the text limit holds; an empty key list refuses every certificate. |

### Not yet covered

<!-- PLACEHOLDER (to be added later): -->
- **Wire protocol** (the interface between front end and backend processes):
  targets are added with the wire protocol itself.
- **Matrix sync responses** as the SDK's own types: the SDK parses them (ruma),
  the backend decodes the event JSON, which `matrix_events` covers.
