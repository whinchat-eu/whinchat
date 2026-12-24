# Whinchat user manual

A short guide for people who use Whinchat. It says what you can do and where to find it; the
other files in `docs/` are for people who build, package or audit the program. The same manual is
inside the program, offline: press **F1**, then **Open the manual**. Its search field finds any
word; Enter jumps to the next hit.

Whinchat is early software. Not everything is tested against the real services (each page says
where that matters), so keep another way to reach people for anything important.

## Install and first start

- **Install.** Build and install from the source with `scripts/dev.sh install` (see the README), or use
  the Flatpak or the Arch package (`docs/packaging.md`). Whinchat needs Qt 6 and a running Secret
  Service (GNOME Keyring, KeePassXC, KWallet with its Secret Service bridge) to keep sign-ins.
  Without one it keeps them in memory until you quit and says so.
- **First start.** A computer that has never run Whinchat opens the **setup assistant**: language,
  look, privacy, your first account and notifications. Every step can be skipped, **Back** goes
  back, and **Skip setup** (or Esc) leaves it. The privacy step shows the choices as they are and
  turns nothing on that sends data out. It does not appear again, and never for a profile that has
  an account or a settings file. Run it again under **Settings > General > Run the setup again**.
- **Try it without an account.** `whinchat --demo` runs with invented accounts and sends nothing
  anywhere.

## Add an account

**Settings > Accounts > Add an account** (or the assistant). Each account runs in its own
background program; a problem with one does not touch the others.

| Service | What you type | Notes |
|---|---|---|
| Microsoft Teams (work or personal) | Nothing: you sign in on Microsoft's page in a window of the program | Your organisation may restrict this (`docs/enterprise.md`). Calendar is included where the account allows it |
| Nextcloud Talk | The address of your Nextcloud server | You approve the sign-in in the browser page of your server |
| Matrix | The address of your homeserver, then user name and password, or single sign-on where the server offers it | Encrypted rooms work; verify devices and people with emoji (`docs/matrix.md`) |
| Mattermost | The address of your server, then user name and password (a code for two-step verification goes after the password, after a space), or `[token]` as the user name and a personal access token as the password | `docs/mattermost.md` |
| Telegram | Experimental. Needs TDLib on the computer and your own API ID and hash from Telegram | Only tested against fakes: `docs/telegram.md` |

Passwords are used once to sign in and are not stored; what is kept is a session token, in the
system keyring. Remove an account under **Settings > Accounts**. **Areas** (Settings > Areas, or the
bar on the left) sort accounts into groups such as Work and Private.

## Conversations, threads, polls and search

- **Read and write.** Pick a conversation in the list. Enter sends, Shift+Enter starts a new line
  (Settings can swap them). What you do not send stays as a draft of that conversation, also
  over a restart; the list shows a pencil on conversations with a draft. The buttons beside the
  field attach files, record a voice message, create a poll, schedule a message ("send later")
  and open the formatting bar.
- **Voice messages.** The microphone is on only while you record. The recording pauses, and is
  kept, when you minimise or hide the window or the screen locks; **Resume** goes on, **Discard**
  drops it.
- **Reply, react, edit.** Open the menu of a message (right click, the menu key, or Ctrl+Up/Down then
  Enter). Reply, react, edit your own message, delete it, copy it, save a file, pin it, start a thread.
- **Threads, polls, pins, "@ me".** Where the service offers them: a thread opens in a panel at the
  right, a poll is a card you vote on, pins sit in a line above the messages, and the **@** button
  lists every message that mentions you (`docs/conversations.md`). A button the service cannot serve
  is not shown.
- **Search.** Ctrl+F searches the saved messages of all accounts; fewer than three letters only
  filter the list. Ctrl+K opens the command palette: type a few letters of a conversation, a person
  or a command.
- **Catch up.** A conversation opened with unread messages shows a line **New** above the first
  unread one; Shift+Page Up or the button above the history jumps there. Ctrl+Shift+U opens the
  next conversation with unread messages. **Mark all as read** is in the menu of a conversation
  (for its account), of an area tile in the left bar (also **All**) and in the space bar; it asks
  first. A read receipt goes out only where you allow them for the account (`docs/comfort.md`).
- **Reply later and bookmarks.** Mark a message to come back to it, with a reminder if you like
  (`docs/quick-access.md`).
- **Text snippets.** Ready-made texts with placeholders such as `{name}` and `{date}`, each with an
  optional short abbreviation (**Settings > Text snippets**). Type `/` in an empty message field,
  then the abbreviation or a part of the name: a preview shows the text filled in, and Enter puts it
  into the field. A click chooses a snippet, a second click inserts it. It is never sent by itself.
- **Windows and split view.** A chat can open in a window of its own (Ctrl+Shift+N) or beside another
  chat (Ctrl+Alt+Right).
- **Notifications.** The desktop shows them. Pause them from the bell in the left bar, mute single
  chats, set quiet hours, or use focus profiles (`docs/contacts-focus.md`).
- **One status on several accounts.** In the status menu at the top of the left bar (or Ctrl+K,
  "Set a status for several accounts") choose a status, the accounts and how long it lasts. When
  the time is up, each account gets back the status it had before. An account whose service has
  no status, or whose status you switched off, is greyed out with the reason.
- **Keyboard.** Everything can be done with the keyboard; `?` or Ctrl+/ lists the shortcuts
  (`docs/shortcuts.md`). F6 moves between the parts of the window.

## Privacy and the padlocks

Whinchat talks to the services of your accounts and to nothing else unless you switch something on.
**Settings > Privacy** says, per account and per function, what is sent and where; the data sheet
lists every host.

- **Off until you switch it on:** the check for updates, crash reports, OpenPGP messages, local
  translation and summary, plugins.
- **Careful by default:** pictures at addresses in a message are never loaded, they stay links; a
  link preview that a service made appears only when you click "Load", and the program fetches
  one itself only when you press "Preview"; tracking parameters are cut from links.
- **Panic lock:** Ctrl+Alt+L (you can change the key) covers the window and empties the views; the
  tray menu has "Lock now" too (`docs/privacy-features.md`). The microphone and the camera stop at
  once. The lock also deletes all drafts.
- **Encrypted cache** of messages, with a retention you choose, and drafts that are sealed too.
- **Backup:** Settings > Backup exports the settings into a file locked with a passphrase. A file
  from elsewhere that needs much more memory to open than Whinchat's own files asks first, and one
  that needs more than 1 GiB is refused.

The **padlock** next to a conversation says how well it is protected, and it never promises more than
was negotiated:

| Padlock | Meaning |
|---|---|
| Unprotected (red) | Sent without encryption |
| Encrypted (blue) | Protected on the way to the server; the provider can read it |
| End-to-end encrypted (green) | Only the people in the conversation can read it |
| Quantum-safe | End-to-end encrypted with post-quantum cryptography; no account type reaches this level yet |

A **shield** is different: it marks a key or a person you have verified.

## Calls

**Calls are new.** They were tested against mock servers and against local test servers and web
clients on one machine, with synthetic devices, not against real servers, so expect rough edges.

- **Who offers them.** Voice and video calls on **Matrix** (one to one) and **Nextcloud Talk** (one
  to one; group calls only with a signaling server that supports them). Video is chosen when the
  call starts; a shared screen takes the place of your camera's picture. **Teams, Telegram and Mattermost** calls are not carried by Whinchat: it only
  tells you that a call started or ended, and you answer it in that service's own app.
- **No button, no call.** A call button appears only where the account can really call. Without the
  media program next to the main program there are none.
- **The lock of a call** uses the same words as the padlocks: *Not protected yet* (red), *Encrypted to
  the server, not end-to-end* (blue: the service could listen in; this is what Matrix and Talk calls
  offer today) and *End-to-end encrypted* (green: shown only when it was really negotiated).
- **Your address.** A direct call lets the other side see your IP address; a relayed one does not.
  The setting "Hide my IP address" allows relayed calls only.
- **Devices.** The microphone and camera open only for a call you answered, and close at hang-up,
  lock or on an error. The camera also pauses while the call window is minimised or hidden.
  Settings > Calls has the devices, a level meter and push to talk.
- **Your local network.** By default a call never connects to an address in your own network
  (such as 192.168.x.x), so nobody in a call can make your computer reach the devices at home or
  at work. Settings > Accounts, "Calls: allow peers in the local network" allows it per account.
- **A new network.** When you change the Wi-Fi, plug in a cable, switch a VPN or wake the computer
  from standby, a running call tries to reconnect by itself. A Talk call through a signaling server
  cannot do this yet and ends instead.
- **Ring sound:** an incoming call rings on the chosen speaker, and you hear a ringback while your own
  call rings at the other end. Settings > Calls switches it off or sets its volume; do not disturb,
  a pause, the quiet hours and a focus profile keep it quiet. Esc in the ring window stops it.
- **Keys:** Ctrl+Alt+A accept, D decline, H hang up, M mute, V camera. Details: `docs/calls.md`.

## Keys and trust

OpenPGP messages are experimental and off until you switch them on (**Settings > OpenPGP**).
**Manage keys and trust** shows your keys and your contacts' keys with a level for each: unknown,
seen, verified or blocked. The level is your own decision, kept on this computer only. Compare a
fingerprint (or its QR code) with the owner before you mark a key verified. **Scan with the
camera** reads the owner's code; the camera is on only while the scan window is open. **Read the
code from a picture** takes a screenshot of the code instead. A different key for an
address you already know is never used silently: you decide to keep the old key, take the new one or
keep both, and nothing is sent in the meantime. On Matrix you verify other devices and people by
comparing emoji. Details: `docs/keys-and-trust.md`, `docs/pgp.md`.

## Organisations

Administrators can set a policy in `/etc/whinchat/policy.d/*.toml`: allowed account types and
servers, a proxy, a company certificate authority, a ban on plugins or calls and more. A policy can
only restrict. A setting it fixes shows "managed by your organisation" and cannot be changed in the
window; the answer to "why can't I?" is then in **Settings > Policy** (`docs/enterprise.md`).

## When something goes wrong

Messages in Whinchat say what happened and what to do next, and keep the technical detail behind a
**Details** button. Nothing in it is a secret or message text, so you can copy it into a bug report.

| What you see | What to do |
|---|---|
| "You are offline" | Check the network. Whinchat connects again by itself. Messages you typed stay in the field |
| "Your message was not sent" | Read the reason under it. The text stays in the field; send it again after you fixed the cause |
| "Your sign-in has expired" | Settings > Accounts, pick the account and sign in again |
| "The background program ... was stopped" | Press **Restart** in the account's settings. If it stops again, save a support bundle |
| "Whinchat could not save its data" | The disk may be full or the data folder not writable; free space, then retry |
| A call button is missing | The service does not offer calls, the account has them switched off, or the media program is missing |
| A setting is greyed out | Your organisation fixes it (see above) |
| Whinchat does not open | It may already run with this profile, or the profile was saved by a newer version (then this version leaves it alone). Start `whinchat` in a terminal to read the reason |
| "A file of your profile could not be read" | The file was moved aside unchanged (its name ends in .unreadable) and the defaults are used. End Whinchat before you repair or rename it back |
| "The stored key list is gone" (OpenPGP) | Put your copy of `pgp-keys.bin` back and restart Whinchat, or press **Start with an empty key list**. Until then nothing is encrypted or signed |
| "The state of the Whinchat encryption could not be read" | Press **Start again** in the bar above the message field. Until then nothing is sent in plain text in that chat |

**Help and support** (Settings) saves a **support bundle**: versions, system facts and redacted logs,
without message text, names or tokens. Look at it before you send it. Not every message of the
program has this treatment yet; the list is in `docs/gui-contract.md` ("Plain error messages").
To start over, **Settings > Privacy > Delete all local data** removes every local file, and the next
start shows the setup assistant again.
