# Enterprise settings

This page is for administrators who roll Whinchat out to many computers. It
covers the policy files, a company certificate authority, a proxy and the
support bundle. None of it is needed for private use, and none of it changes
what the application does when no policy file exists.

A policy can only restrict. There is no key that switches a protection off,
allows a host that the data sheet does not list, or lets a person skip a
certificate check. Whatever the policy says, certificate and host name checks
stay mandatory and TLS 1.2 stays the lowest version.

## Policy files

Whinchat reads every `*.toml` file of

    /etc/whinchat/policy.d/

once, at start. Files are read in the order of their names (`10-base.toml`
before `20-site.toml`). Files that do not end in `.toml`, and names that start
with a dot, are ignored. At most 64 files are read.

A file is used only when all of this holds; otherwise the whole file is
ignored, a warning is logged and the policy page shows why:

- it is a regular file (symbolic links, pipes and devices are refused; the file
  is opened without following links and without blocking);
- it belongs to root and is not writable by its group or by others;
- it is at most 64 KiB, valid UTF-8 and valid TOML;
- `policy_version = 1` is present and every value has the documented type.

Unknown keys do not invalidate a file. They are ignored and shown as a warning,
so a file written for a newer version still restricts what this version
understands. An unknown `policy_version` is different: the file is ignored as a
whole, because this version cannot know what it means.

An ignored file never loosens anything that other valid files fix, and it never
stops the application. If you want an invalid file to be an error instead, see
`strict_on_error` below.

### Schema, version 1

```toml
policy_version = 1                    # required, must be the integer 1
description = "Managed by IT"         # shown on the policy page (200 characters)

strict_on_error = false               # see below
require_quantum_safe = true           # only post-quantum connections
plugins = "forbidden"                 # "allowed" (default) or "forbidden"
crash_reports = "forbidden"           # same, for the crash report feature
ai = "forbidden"                      # same, for local AI features
pgp_network = "forbidden"             # same, for OpenPGP key lookups (WKD, key servers)
mls = "forbidden"                     # Whinchat-to-Whinchat encryption: "allowed", "forbidden" or "required"
calls = "forbidden"                   # no voice or video calls at all
call_video = "forbidden"              # voice only; no camera, no video from others
screen_share = "forbidden"            # no screen sharing in calls
calls_hide_ip = true                  # calls only through relays: peers never see the device address
require_proxy = true                  # plugins, link previews, model downloads and Telegram only through a proxy

[network]
deny_hosts = ["*.corp.example", "tracker.example.com"]   # those paths never contact these names

[backends]
allow = ["talk", "matrix"]            # corp, talk, matrix, telegram, teamserver (Mattermost)

[servers]                             # only for talk, matrix and teamserver
talk = ["chat.example.com", "*.corp.example"]
matrix = ["matrix.example.com"]
teamserver = ["mattermost.example.com"]

[retention]
max_cache_days = 30                   # the message cache keeps at most this long
forced_self_delete_days = 7           # the self-deleting cache period is at most this
max_history_days = 90                 # no history older than this stays in the cache

[locked]                              # settings fixed to a value
check_updates = false
load_external_on_click = true
notification_hide_content = true
plugins_enabled = false
require_quantum_safe = true
```

| Key | Meaning |
| --- | --- |
| `description` | A line for the policy page. Control characters are removed. |
| `strict_on_error` | When true in a valid file and any other file had to be ignored, no account can be added until the problem is fixed. Accounts that exist keep running. |
| `require_quantum_safe` | Same as the setting in Security. Telegram cannot report a post-quantum key exchange, so it cannot be added while this is on. |
| `plugins` | `"forbidden"`: no plugin starts, the switch is off and disabled. |
| `crash_reports`, `ai`, `pgp_network` | `"forbidden"` switches off the feature of that name where it exists. The core offers `PolicyView::crash_reports_allowed()`, `ai_allowed()` and `pgp_network_allowed()`; a feature has to ask before it starts. |
| `calls`, `call_video`, `screen_share` | `"forbidden"` switches calls off at the core: a call is neither started nor answered (an incoming one is declined as blocked by the policy), no media process is started, no microphone or camera is opened. `call_video` keeps voice calls and removes video, and with it screen sharing; `screen_share` removes only the sharing. The core offers `PolicyView::calls_allowed()`, `call_video_allowed()` and `screen_share_allowed()`; a policy can only forbid, there is no value that allows what a backend or the person's settings do not. The proxy rules below (`require_proxy`, `network.deny_hosts`) also hold for the media route of a call (`docs/calls-architecture.md`). |
| `mls` | The Whinchat-to-Whinchat encryption with MLS (`docs/mls.md`). `"forbidden"` switches it off and disables the switch: no session is started or accepted, a wire message shows only its hint line, and a conversation that still has a session refuses to send (nothing in plain text). `"required"` switches it on and locks it on; a session cannot be ended by the person, and an end from the other side makes the session wait for a rebuild instead of opening plain text. It does not force a session where none exists (the other side may not use Whinchat). `"forbidden"` in any file wins over `"required"`. The core offers `PolicyView::mls_allowed()` and `mls_required()`. |
| `calls_hide_ip` | `true` forces the setting "Hide my IP address" for calls on (it is off by default). Calls then use only relayed candidates from a TURN server of the account's server; a call whose server offers no relay does not start and ends as blocked. A policy can only force it on; `false` is the same as not setting it. Also lockable as `locked.calls_hide_ip = true`. The core offers `PolicyView::hide_ip_required()`. |
| `require_proxy` | The paths that make their own connections (plugin HTTP, link previews, model downloads, PGP key lookup, crash report upload, update check, Telegram) never connect directly. With a proxy in force they use it; with none (or a host on the exception list) the connection is refused with a message. See "Proxy and SSRF". |
| `network.deny_hosts` | Host names those paths never contact: an exact name or `*.suffix` (subdomains only, like `servers`). The lists of all files add up. It applies with and without a proxy. A server address typed for an account (Talk, Matrix, Mattermost) is checked against it too, and refused like a server that is not on the `servers` list. |
| `backends.allow` | The backends that may be used. Accounts of other backends cannot be added, and stored ones are not started (they stay in the list, marked as blocked by the policy). |
| `servers.<backend>` | Host names a server may have. An entry is an exact name or `*.suffix`, which matches subdomains of the suffix but not the suffix itself. A port in the address does not matter. |
| `retention.max_cache_days` | Longest time the encrypted message cache may keep messages. The choices in the cache settings are limited to what fits; a longer saved choice is shortened. The steps offered are 1 hour, 1 day, 7 days, 30 days, 90 days and one year, so a limit rounds down to a step (a limit of 0 days turns the cache off). |
| `retention.forced_self_delete_days` | Upper bound for the time messages are kept, like `max_history_days`: the shorter of the two applies, and the person may still choose a shorter time. |
| `retention.max_history_days` | No cached message is kept longer than this, whatever the person chose. |
| `locked.<key>` | The value is fixed. The setting is shown disabled with the note "Managed by your organisation". |

The settings that can be locked are `require_quantum_safe`, `plugins_enabled`,
`check_updates`, `load_external_on_click`, `notification_hide_content` and
`calls_hide_ip`. A policy
can only restrict, so only the safer value is accepted: `require_quantum_safe`,
`load_external_on_click`, `notification_hide_content` and `calls_hide_ip` can be locked to `true`;
`plugins_enabled` and `check_updates` (both off by default) can be locked to
`false`. The other value is ignored with a warning in the policy view. The
dedicated keys above (`require_quantum_safe = true`, `plugins = "forbidden"`) always
win over `[locked]`.

Forcing the update check off through `[locked] check_updates` is stored in the
update state file as well as shown in the setting, because that is where the
check reads its switch. Removing the policy therefore leaves the last forced
value until the person changes it. The other forced values are only applied
while the policy is present: the person's own choice stays in the settings file
untouched.

### Precedence

Files are merged in the order of their names. Because a policy only restricts,
the merge never lets one file undo another:

- yes/no restrictions (`require_quantum_safe`, `require_proxy`, the `"forbidden"` gates,
  `strict_on_error`) are true when any file says so;
- `network.deny_hosts` lists of all files are added together;
- `backends.allow` lists are intersected;
- each file's `servers` list for a backend is a separate condition: a server
  must match the list of every file that has one;
- retention numbers take the smallest value;
- for `[locked]`, the later file wins when two files fix the same setting to
  different values. The policy page names the file that decided.

### Invalid files and `strict_on_error`

An invalid file is ignored entirely, never half applied. The application starts,
a banner on the policy page and a log entry say which file was ignored and why
(the reason names the problem, never a value of the file).

An administrator who prefers to fail closed puts `strict_on_error = true` in a
valid file. While any other file is ignored, adding an account is refused with
a message pointing to the policy page. Existing accounts are not touched, so a
typing mistake in one file cannot lock people out of their conversations.

### Edges that stay open

- A `[locked]` entry only takes restrictive values (plugins off, update check off, reports and
  network features forbidden). A permissive value is ignored with a warning, so a file cannot
  open what another layer closed.
- While the policy files cannot be read at all (a damaged folder, a missing permission), the
  application behaves as without a policy, unless a valid file sets `strict_on_error`.
- Flatpak: the policy path is trusted when its owner is root or the overflow user (65534).
- The proxy rules have gaps that are listed, with the residual risk, in "Proxy and SSRF" below.

### Policy page

Settings has a read-only "Policy" page. It lists the policy files and whether
each one is applied, every fixed setting with its value and the file that fixed
it, the restrictions (backends, servers, retention), and the warnings. Without
any policy file it says that no policy is active.

### Testing a policy

Debug and test builds read the folder named by the `WHINCHAT_POLICY_DIR`
environment variable instead; the owner check then compares against the current
user. Release builds ignore the variable, so it cannot be used to bypass a real
policy.

### Flatpak

Inside the Flatpak sandbox `/etc` is the runtime's, not the host's. Whinchat
therefore also looks in `/run/host/etc/whinchat/policy.d`, which is the host's
`/etc` when the sandbox is given read access to it. This is not granted by the
manifest: `--filesystem=host-etc:ro` exposes all of `/etc`, which is not narrow
enough for an application that is meant to see nothing of the host. An
administrator who wants policies in the Flatpak runs, once per machine:

    flatpak override --system --filesystem=host-etc:ro eu.whinchat.Whinchat

Files that are root-owned on the host appear in the sandbox as owned by the
overflow user id (the kernel's `overflowuid`, normally 65534), because the
sandbox has its own user namespace. Inside a Flatpak Whinchat therefore accepts
owner 0 and the overflow id. The permission checks (no group or world write, no
links) are the same. This follows from how user namespaces work and has not
been tested on a managed fleet; please report what you see.

## Own certificate authority

Settings, Network, "Additional certificate authorities" adds PEM files of root
certificates, for example a company root that signs the internal servers.
These roots are added to the system's roots. Nothing is replaced and no check
is relaxed: the chain, the host name and the validity are still verified for
every connection, and TLS 1.2 stays the minimum.

A certificate file is refused when:

- it holds a private key (the file is not read further);
- it is bigger than 128 KiB, holds more than 16 certificates, or a certificate
  is bigger than 8 KiB or all together are over 48 KiB;
- it holds something that is not a certificate, or a certificate that the TLS
  library cannot use as a root.

Accepted certificates are stored as `trust/<sha256 fingerprint>.pem` in the
configuration folder (mode 0600). They are loaded by the application's own HTTP
clients, by the Nextcloud Talk, Matrix and Teams backends and by their
processes. The security details of an account show how many own authorities
are in use. Telegram's library has its own trust handling and is not covered.

An administrator who installs the company root in the system trust store needs
none of this: Whinchat reads the system roots too (see [tls.md](tls.md)).

## Matrix single sign-on

The sign-in with single sign-on opens the homeserver's page in the system browser, which uses
its own proxy and certificate settings, not Whinchat's. Whinchat itself listens on `127.0.0.1`
(a random port, one request, five minutes at most) for the browser's return; a host firewall
that blocks loopback connections breaks only this sign-in. Requests that are not the return
(a probe by a local program or by a web page) get a `404` and do not end the sign-in; only
the five minutes do. Each connection is read with its own three-second limit, side by side.

**Residual risk on a computer that several people use.** The return address holds a random
nonce (128 bits, in the path) that only the browser and this program know. The page is opened
through Qt's `openUrlExternally`, which hands the address to the system's opener (`xdg-open`
or the browser) on its command line; another user of the same computer who can read
`/proc/<pid>/cmdline` (no `hidepid`) could read the nonce and send a login token of their own
account to the listener before the browser does. The result would be a sign-in to the other
person's account (login CSRF). Qt offers no way to open an address without a command line
in an ordinary (not Flatpak) installation, and a second secret that only the browser holds
would need a first page served by this program, which the homeserver flow does not leave
room for. On a single-user computer this does not apply; on a shared one mount `/proc` with
`hidepid=2` or do not use the browser sign-in. In a Flatpak the portal opens the address over
D-Bus and the command line holds nothing. The policy's `allow` and `[servers]`
rules apply to it like to a password sign-in.

## Proxy

Settings, Network offers three modes:

- **System** (default): `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and `NO_PROXY`
  from the environment, as most programs do.
- **No proxy**: connect directly, whatever the environment says.
- **Manual**: an `http://` or `https://` proxy with host, an explicit port,
  an optional user name and password, and a `NO_PROXY` list (names, suffixes,
  addresses, networks).

An explicit setting overrides the environment. The proxy is used with the
`CONNECT` method, so TLS runs end to end between Whinchat and the server; the
proxy sees the host name and port and the amount of data, not the content. The
certificate check, the post-quantum requirement and the transport details work
as without a proxy.

The proxy and the company certificate authority apply to the connections of the
account backends, of the update check, of the PGP key lookup, of the crash report
upload, of the plugin HTTP provider, of link previews and of the download of AI or
translation models. Telegram is a
special case, see "Telegram" below. Settings, Network lists for each
of these paths whether it goes "through the proxy", "direct", is "refused" or
(the summary of a conversation, which only talks to a model server on this
computer or your own network) is a "local server, no proxy" by design.

Rules that keep this safe:

- The user name and password are only accepted for an `https://` proxy. A plain
  `http://` proxy hop would carry them in the clear, so the setting is refused
  rather than sent. (A proxy that needs a login but only offers plain HTTP can
  be given in the environment; that is the administrator's decision then.)
- The password is stored in the system keyring only (never in the settings
  file) and is handed to the backend processes through the secret broker, in
  their environment, not on a command line.
- A stored proxy setting that does not check out stops the connections. It
  never falls back to a direct connection.
- The sandbox of each backend process allows exactly the proxy's port in
  addition to the ports of its servers. This works with Landlock ABI 8 and
  ABI 9 alike (the ports come from the profile, not from a kernel feature that
  only newer kernels have).
- Telegram: see "Proxy and SSRF" below.

The settings are in `netconf.json` in the configuration folder.

## Proxy and SSRF

Plugin HTTP, link previews, model downloads, the PGP key lookup, the crash report
upload and the update check fetch addresses that a plugin, a message, a registry
entry, a mail address or a setting names. Without protection a hostile address could
make Whinchat talk to a server inside your network (SSRF). Before the proxy
support these paths protected themselves by resolving the name themselves,
refusing every non-public address, and connecting to exactly the addresses they
had checked (pinning). A proxy resolves names itself, so pinning cannot work
through it. Because of that, these paths used to ignore the proxy and connect
directly; on a network that blocks direct connections they failed.

### What happens now

All of these paths use one function (`whinchat_plugin_net::Egress::connect`), which
decides per connection, from the network settings and the policy. Plugin HTTP,
link previews and model downloads call it in `whinchat-plugin-net`; the update
check and the PGP key lookup call it through `core/netconf.rs` (`guard`), the crash
report upload from `whinchat-crashreport`:

| Situation | What happens |
| --- | --- |
| No proxy applies (setting "No proxy", or "System" without a proxy variable, or the host is on the exception list) | As before: the name is resolved here, every address must be public, the connection is pinned to those addresses. |
| A proxy applies | The name is **checked** instead of resolved, then the client sends `CONNECT name:443` to the proxy. TLS runs end to end to the server; the certificate and the name are checked as always. |
| The proxy setting is broken, or `require_proxy` is set and no proxy applies | The connection is refused ("proxy setting or policy does not allow this connection"). Nothing is contacted. |
| The proxy does not answer, answers `407`, `403`, `5xx`, a redirect, or something too big | The request fails. There is **no fallback** to a direct connection, and no policy key that would allow one: a policy can only restrict. |

The checks before a proxied connection, for the first URL and again for **every
redirect hop**:

- `https`, port 443, no user name or password in the address (this part is checked for
  a direct connection too);
- the host is a DNS name. Address literals are refused in every spelling the URL
  parser or an old resolver reads as an address: decimal (`2130706433`), hex
  (`0x7f.1`), octal (`0177.0.0.1`), short forms (`127.1`), IPv6, IPv4-mapped IPv6
  (`[::ffff:7f00:1]`), with a zone. Any name whose last label is a number is
  refused;
- not `localhost`, not a single label (`intranet`), not a name that ends in
  `.localhost`, `.local`, `.internal`, `.lan`, `.intranet`, `.corp`, `.home`,
  `.private`, `.localdomain`, `.arpa` (this includes `.home.arpa`), `.svc`
  (Kubernetes services), `.test`, `.intra`, `.domain` or `.localnet`;
- no address spelled into the name: four numbers in a row, separated by dots or
  dashes (`10.0.0.1.nip.io`, `a-10-0-0-1.sslip.io`), the form of wildcard-DNS
  services that answer with that address;
- the name is not on `network.deny_hosts` of the policy (also checked without a
  proxy);
- user-name tricks (`https://good.example@127.0.0.1/`, `https://127.0.0.1#@good.example/`,
  a backslash) are decided by what the URL parser says the host is; the check
  and the connection use that same host.

The three further paths:

- **PGP key lookup** (Web Key Directory and key server). The mail address comes from a
  conversation partner, so its domain is not trusted: `bob@127.0.0.1`, `bob@2130706433`
  and a mail domain such as `wiki.corp` reach nothing (no address in any spelling as a mail domain; a
  name goes through the checks above, or through the address check when it is resolved
  here). A key server that is `https` must be on port 443 (any other port is refused);
  a key server on this computer (`http://localhost`, `127.0.0.1`, `::1`) is asked
  directly and never through a proxy, as before.
- **Crash report upload.** The address is the one you configured; it is checked like any
  other (public name, `https`, port 443). A collector on another port, or on an address
  of your own network, is refused: the upload needs a public name on port 443 (through a
  proxy the proxy decides where that goes). The refusal shows as "network" error in the
  crash dialog; nothing is sent.
- **Update check.** `api.github.com`, as before, now also under `require_proxy`,
  `deny_hosts` and a broken proxy setting.

The paths keep their own limits through the proxy: plugin HTTP still accepts
only the hosts the person granted to that plugin (also after a redirect); link
previews are still capped (256 KiB of a page, 2 MiB of a picture), refuse
redirects to anything that fails the rules above, and accept only the content
type that was asked for; model downloads still stay on the host of the registry
entry and are verified by size and SHA-256 before anything is installed. The
timeouts, the redirect limit (3) and the header limits are the same.

### Calls

A call opens its sockets in the interface, never in the media process (see
`docs/calls-architecture.md`, section 5), and every one passes the same rules:

| Situation | What happens |
| --- | --- |
| The server of an ICE entry is on `deny_hosts` or fails the address rules | The entry is left out. With "Hide my IP address" and no other relay the call ends as blocked. |
| `require_proxy`, a proxy applies | Only TURN over TCP (`?transport=tcp`) or TLS (`turns:`) through the proxy's `CONNECT` is used, with the proxy login. UDP (STUN, TURN over UDP, direct media) is not possible and is not tried. If no relay is left the call ends as blocked with the reason. |
| `require_proxy`, no proxy applies, or the proxy setting is broken | Nothing is contacted; the call ends as blocked. |
| A datagram to a peer | The destination is checked for every packet: never loopback, link-local, multicast or unspecified, never a denied address. Peers on a private network are allowed, because two devices on one LAN call each other directly. |
| "Hide my IP address" (setting or `calls_hide_ip`) | No host or server-reflexive candidate, no STUN request, no direct socket. Only the relay is used; its address in the offer carries no related address, so the peer never learns this device's address. A call that would be direct ends as blocked. |

The servers of a call come from the account's server (their addresses and credentials
are not logged). The pump contacts only those, plus the peer addresses the other side
sends. Servers on a private address (a TURN server inside a company network) are used only
when the account's own server is in a private network too; otherwise ICE servers must be public
addresses. Loopback and link-local addresses are never used.

### Residual risk

What the proxy path cannot do, honestly:

- **The proxy resolves the name.** Whinchat cannot see where it points. A name
  that is public on the internet but resolves to an internal address on the
  proxy's side (split-horizon DNS, a hostile name with a short TTL that the
  proxy resolves to a private address, a wildcard-DNS service that the list
  above does not recognise) makes the proxy connect to that internal address.
  This is an SSRF through the proxy. Whinchat has no way to check the address
  after `CONNECT` (the tunnel is opaque). Even then the server must present a
  valid certificate for the name, so content is only read from a host that
  controls that certificate; but a request is sent.
- **Mitigations you control.** The proxy should refuse `CONNECT` to private,
  loopback and link-local ranges and to internal zones; most proxies can.
  `network.deny_hosts` can name internal zones that the built-in suffixes do
  not cover. Plugin HTTP only reaches hosts that a person granted to that
  plugin, and model downloads only the registry host, so for them the
  exposure is small; link previews can reach any public name that a message
  contains, which is why they are the path to look at first. `require_proxy`
  keeps the paths from silently using a direct route, and `plugins =
  "forbidden"` / `ai = "forbidden"` switch the paths off.
- **No allow list for link previews.** The policy has no list of allowed
  preview hosts. A list of the names a person may preview would defeat the
  feature. (Plugins and models do have such lists, see above.)
- **The built-in suffixes and the "four numbers" rule are lists and a rule of
  thumb, not proof.** A name such as `a1-2-3-4.example.com` is refused although
  harmless; a wildcard-DNS service with a different spelling is not recognised.
- **The mail domain of a key lookup** can still name a public host that an attacker runs
  (a request goes there, as for any key lookup the person starts). Without a proxy such a
  name that resolves to a private address is refused; through a proxy the proxy decides.
- **`NO_PROXY` exceptions** go direct with the old, stricter check (public
  addresses only), so an internal host on the exception list cannot be reached
  by these paths. That is intended.
- **Credentials in the proxy address of the environment** are passed on to the
  proxy as `Proxy-Authorization` over the proxy hop, as most programs do. An
  `http://` proxy with credentials carries them in the clear (a decision of
  whoever sets the variable; the settings page refuses it).

### Telegram

Telegram's library (TDLib) opens its own connections to Telegram's data centres
by address, so no name checks, exception lists or pinning of ours can apply, and
the application cannot see them. What exists:

- **The decision** is one function, `whinchat_tls::netconf::NetConf::transport_proxy`
  (wrapped as `whinchat_plugin_net::Egress::telegram`), which reads the same
  settings: **Manual**, or **System** with a proxy variable: that proxy for
  everything (the exception list is not applied, since the library dials
  addresses, not names); **No proxy**: direct; a broken setting, an `https://`
  proxy (the library cannot speak TLS to its proxy) or `require_proxy` without a
  proxy: an error, the account must not connect.
- **The wiring** is in `whinchat-host`: for a Telegram account it builds the proxy
  from the host's options (`NetConf::from_options(&options).transport_proxy(credentials, &env)`),
  turns it into a `ProxyPolicy` and hands it to `TelegramFactory::with_proxy`. The
  backend then sends TDLib's `addProxy` (type `proxyTypeHttp`, `CONNECT`) or
  `disableProxy` right after `setTdlibParameters`, before any sign-in prompt. An error
  (broken setting, `https` proxy, `require_proxy` without a proxy) becomes
  `ProxyPolicy::Blocked`: no client is started and nothing falls back to a direct
  connection. `whinchat_tls::route::TELEGRAM_APPLIES_PROXY` is `true`. Only tested
  against the fake `libtdjson`, never with a real proxy and a real TDLib (see
  [telegram.md](telegram.md), "Needs a human test").
- A proxy carries only the library's own encrypted transport; the hosts are the
  same as without a proxy.
