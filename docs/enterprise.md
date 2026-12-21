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

[backends]
allow = ["talk", "matrix"]            # corp, talk, matrix, telegram

[servers]                             # only for talk and matrix
talk = ["chat.example.com", "*.corp.example"]
matrix = ["matrix.example.com"]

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
| `backends.allow` | The backends that may be used. Accounts of other backends cannot be added, and stored ones are not started (they stay in the list, marked as blocked by the policy). |
| `servers.<backend>` | Host names a server may have. An entry is an exact name or `*.suffix`, which matches subdomains of the suffix but not the suffix itself. A port in the address does not matter. |
| `retention.max_cache_days` | Longest time the encrypted message cache may keep messages. The choices in the cache settings are limited to what fits; a longer saved choice is shortened. The steps offered are 1 hour, 1 day, 7 days, 30 days, 90 days and one year, so a limit rounds down to a step (a limit of 0 days turns the cache off). |
| `retention.forced_self_delete_days` | Upper bound for the time messages are kept, like `max_history_days`: the shorter of the two applies, and the person may still choose a shorter time. |
| `retention.max_history_days` | No cached message is kept longer than this, whatever the person chose. |
| `locked.<key>` | The value is fixed. The setting is shown disabled with the note "Managed by your organisation". |

The settings that can be locked are `require_quantum_safe`, `plugins_enabled`,
`check_updates`, `load_external_on_click` and `notification_hide_content`. A policy
can only restrict, so only the safer value is accepted: `require_quantum_safe`,
`load_external_on_click` and `notification_hide_content` can be locked to `true`;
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

- yes/no restrictions (`require_quantum_safe`, the `"forbidden"` gates,
  `strict_on_error`) are true when any file says so;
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
- Plugin HTTP clients, link previews and the AI model download use their own connections and do
  not go through the proxy of the policy page; the Telegram backend ignores it, too.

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
that blocks loopback connections breaks only this sign-in. The policy's `allow` and `[servers]`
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
account backends and of the update check. The connections of the plugin HTTP
provider, of link previews and of the download of AI or translation models pin
their own addresses and certificates and connect directly; they do not use the
proxy. On a network that blocks direct connections they fail, and they never
fall back to something less safe. The Telegram backend does not use the proxy.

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
- Telegram's library does not use the proxy. An account of that backend
  connects directly; the policy keys `require_quantum_safe` and
  `backends.allow` can keep it out.

The settings are in `netconf.json` in the configuration folder.

## Support bundle

Settings, Support, "Create support bundle" writes
`whinchat-support-<time>.tar.gz` into a folder you choose. It is made on your
computer and never uploaded; you decide whether to send it.

It holds:

- `versions.txt`, `system.txt`: Whinchat and Qt versions, kernel, Landlock ABI,
  seccomp, whether Flatpak is in use;
- `settings.json`: a fixed list of settings (language, theme, switches), no
  account data;
- `policy.txt`: a summary of the policy;
- `features.txt`, `processes.txt`, `traffic.txt`: which features are on, the
  state and sandbox of each backend process, and counts of requests per
  feature and data category;
- `logs/`: the last lines of each process log, scrubbed with the same redaction
  as the application's logs;
- `MANIFEST.txt`: every file with its size.

It never holds messages, tokens, keys, passwords, proxy credentials, contact
names, account names or the contents of the cache. Server host names are left
out unless you tick "include server host names".

## Data sheet

None of these features adds a host to the data sheets, because none of them
contacts one of its own: policy files and the support bundle are local and send
nothing, and a proxy only carries the connections that the data sheets already
list. The proxy you configure is the one extra address Whinchat connects to
(every connection goes through it); it is shown in Settings, Network and, as a
mode, in the security details of an account.

## For developers

- The policy is loaded once into a `PolicyView` (crate `whinchat-policy`) that
  the core holds. Features ask it; none of them parses files.
- Everything that is not the GUI process's own (the plugin HTTP provider, for
  instance) has to apply `core::netconf::configure` to its HTTP client so it
  uses the proxy and the extra roots.
- The parser and the certificate loader are fuzzed: targets `policy_parse` and
  `net_settings`, see [fuzzing.md](fuzzing.md).
