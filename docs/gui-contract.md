# GUI contract

The Qt Quick front end (`crates/whinchat-gui`) is split in three layers. This
file is the binding interface between the last two: the Rust bridge and the QML.
QML can be written from this file alone; `docs/gui-contract-requests.md` lists what the first QML implementation found missing.

1. **Core** (`src/core/`, no Qt): talks to backends through the `Backend` /
   `BackendFactory` traits only, holds the application state, runs on a tokio
   runtime. Unit-tested without Qt.
2. **Bridge** (`src/bridge/`, cxx-qt): the QML singleton `App` (scalars and
   actions) and seven list models (QML singletons too). Updates from async tasks
   reach the UI thread through `CxxQtThread::queue`; the UI thread never blocks.
3. **QML** (`qml/`): views, theme, icons. `import eu.whinchat.app` gives the
   singletons `App`, `AccountsModel`, `AreasModel`, `ConversationsModel`,
   `MessagesModel`, `SecondMessagesModel`, `TrafficModel`, `DataSheetModel`, `Notifications`, `Messaging` (plus `Theme`, `Util`).

Everything below is exact: names are case sensitive.

## Concepts

- **Account** (one signed-in account = one backend instance). Identified by
  `accountId`, an opaque string (`<backend>:<profile>`; never parse it). It
  stays the same until the account is removed. The user owns `label`, `color`,
  `abbr` and the area of an account; the backend owns `name` (its display name).
- **Area**: a user-defined group of accounts (for example Work, Private).
  `areaId` is opaque. An account is in at most one area or in none. The virtual
  area **All** has the id `""` and is not part of `AreasModel`; it shows every
  account, also unassigned ones.
- **Conversation key**: `key` is the opaque, unique id of a conversation across
  accounts (`accountId` + `convId` combined). Compare keys only for equality.
  Actions take `accountId` and `convId` separately.
- The **selected conversation** is `(currentAccountId, currentConvId)`. Sending
  goes out as the account of the selected conversation.
- The **split view** shows a second conversation next to it (`second`,
  `SecondMessagesModel`; also of another account). Each pane is a *pane*: 0 is
  the selected conversation, 1 the second one. `focusedPane` is the pane the
  person works in; only the conversation of that pane counts as read (its unread
  count is zeroed and the backend's `mark_read` is called), a conversation that
  is shown in the other pane keeps counting new messages until that pane gets
  the focus. A conversation is in at most one pane: selecting the second pane's
  conversation in pane 0 moves it over, and `selectSecond` refuses the one of
  pane 0.

## Enums (string values)

| Where | Values |
|---|---|
| level (`level`, `currentLevel`) | `unprotected`, `encrypted`, `e2e`, `quantum`, `unknown` (weakest to strongest, `unknown` = the backend reported nothing) |
| account `state` | `connecting`, `connected`, `reconnecting`, `offline`, `blocked` (the security policy refused the connection) |
| `connection` (all accounts together) | `connected` (at least one connected), `reconnecting`, `offline` |
| conversation `kind` | `direct`, `group`, `channel`, `notes` |
| account `kind` | `work`, `personal` |
| `presence` names | `available`, `busy`, `dnd`, `away`, `brb`, `offline`, `unknown`; to set: the same without `unknown`, plus `auto` |
| `signInState` | `idle`, `waiting` (device code shown), `browser` (address wanted), `step` (one input is wanted, `signInStep` says which), `done`, `failed` |
| data category (`categories` of the data sheet, comma separated) | `account`, `messages`, `contacts`, `presence`, `files`, `calendar`, `metadata` |

## `App` properties

Read-only for QML. Changes go through the invokables below. `notify` signals
are the usual `<name>Changed`.

| Name | Type | Meaning |
|---|---|---|
| `signedIn` | bool | at least one account exists |
| `connection` | string | see enums; the offline/reconnect banner |
| `busy` | bool | a request is running |
| `errorText` | string | last error, already translated, `""` when none (clear with `clearError`) |
| `errorInfo` | string | JSON `{"title", "next", "detail"}` for the error shown, `""` when there is none: what the person was doing, what to do next (both translated, either may be `""`) and a technical line for the fold "Details" (see "Plain error messages") |
| `firstStartDone` | bool | the setup assistant of the first start was finished or skipped (see "First start and help"); set with `setUi("firstStartDone", "true")` |
| `language` | string | `en`, `de`, `fr` (change: `setLanguage`) |
| `theme` | string | `system`, `light`, `dark`, `high-contrast-light`, `high-contrast-dark`, `solarized-light`, `solarized-dark` (change: `setTheme`); see `docs/themes.md` |
| `accent` | string | the person's accent colour as `#rrggbb`, `""` = the theme's own (change: `setAccent`) |
| `revision` | int | grows when texts change; pass it to `tr` so bindings refresh |
| `signInState` | string | see enums |
| `signInUrl` | string | page the person opens |
| `signInCode` | string | device code to type there (empty for the browser flow) |
| `signInBackend` | string | backend id of the running sign-in, `""` when idle |
| `signInStep` | string | while `signInState` is `step`: the input asked for, `phone`, `code` or `password` (a step the interface does not know ends the sign-in with `Unsupported`); `""` otherwise |
| `signInInfo` | string | while `signInState` is `step`: `{"hint": text, "resendAt": epoch ms}`. `hint` is the hint the account set for its two-step password (plain text, `""` without); `resendAt` is when Telegram allows a new code (the code step; `0`: not offered). It is set when a step is shown and kept when the same step is shown again after a wrong input, so the countdown keeps running; `""` otherwise |
| `verifyJson` | string | `{"state","account","with","emojis","reason","error"}` of the verification of a device or person, see "Verification of devices and people" |
| `membersJson` | string | `{"state","account","conversation","members","truncated","error"}`: the people of a conversation with the state of their keys, see "People of a conversation" |
| `spacesJson` | string | `{"available","current","spaces","rooms"}`: the Matrix spaces and the rooms of one not joined, see "Spaces" |
| `ssoJson` | string | `{"state","server","providers"}`: what the typed homeserver offers for single sign-on, see "Single sign-on" |
| `keyBackupJson` | string | `{"state","account","working","keyWaiting","restored","error"}` of the key backup of an account (never the key), see "Key backup" |
| `lastAddedAccount` | string | `accountId` of the account added last (set when `signInState` becomes `done`); open its settings so the person can adjust label, colour, abbreviation, area |
| `backendsJson` | string | `[{"id":"corp","needsServer":false,"needsPassword":false,"kinds":["work","personal"]},{"id":"talk","needsServer":true,"needsPassword":false,"kinds":[]},{"id":"matrix","needsServer":true,"needsPassword":true,"kinds":[]},{"id":"telegram","needsServer":false,"needsPassword":false,"stepwise":true,"experimental":true,"kinds":[]},{"id":"teamserver","needsServer":true,"needsPassword":true,"kinds":[]}]` backends that can be added (`stepwise` and `experimental` are always present, `true` for Telegram only); `needsServer` means `beginSignIn` needs a server address; `needsPassword` means the account is added with `beginPasswordSignIn` instead (a server address, a user name and a password); `kinds` empty means no choice; `stepwise` means the account is added with `beginStepwiseSignIn` and `continueSignIn`; `experimental` means the service was not yet tried against the real thing: the account chooser shows the word "Experimental" on its card |
| `currentArea` | string | selected area id, `""` = All |
| `allUnread` | int | unread of all accounts |
| `currentKey` | string | key of the selected conversation, `""` when none |
| `currentAccountId` | string | `""` when none |
| `currentConvId` | string | `""` when none |
| `currentTitle` | string | title of the selected conversation (already translated for the notes chat) |
| `currentAccountName` | string | label of the selected conversation's account |
| `currentAccountColor` | string | `#rrggbb`, `""` when none |
| `currentAccountAbbr` | string | 1 to 3 characters |
| `currentAccountState` | string | account state of the selected conversation's account, `""` when none |
| `currentLevel` | string | protection level of the selected conversation (conversation data when fetched, else account data), `unknown` when none |
| `currentCapCalendar`, `currentCapCalls`, `currentCapReactions`, `currentCapAttachments`, `currentCapReadReceipts`, `currentCapTypingIndicator`, `currentCapPresence`, `currentCapLinkPreviews` | bool | capabilities of the selected conversation's account; hide what is false. All false when nothing is selected |
| `presence` | string | own presence of the selected conversation's account (else of the first account) |
| `requireQuantumSafe` | bool | global switch "only quantum-safe connections" (default false); change: `setRequireQuantumSafe` |
| `loadExternalOnClick` | bool | server-side link previews show only on click (default true); change: `setLoadExternalOnClick` |
| `notificationHideContent` | bool | notifications without message text (default false); change: `setNotificationHideContent` |
| `callsHideIp` | bool | "Hide my IP address" in calls: only relayed routes, no call without a relay server (default false; the policy key `calls_hide_ip` forces it on and the setting is then shown as managed); change: `setCallsHideIp` |
| `dataSheetAccount` | string | account whose data sheet `DataSheetModel` holds, `""` when none |
| `backupJson` | string | state of the settings export and import, see "Settings export and import" below |
| `placeholdersJson` | string | `[{"id","backend","label","color","abbr","server","area"}]`: accounts from an imported file that wait for a sign-in (`[]` when none) |
| `checkUpdates` | bool | opt-in of the update check (default false); change: `setCheckUpdates` |
| `pluginsEnabled` | bool | master switch of the EXPERIMENTAL plugins (default false); change: `setPluginsEnabled` |
| `pluginsJson` | string | `{"available", "plugins": [{"name", "version", "description", "declared": [{"id": "log"\|"net.http_get", "granted"}], "hosts", "enabled", "state": "off"\|"idle"\|"running"\|"failed", "reason", "retryIn" (seconds, `null` when given up), "canTest", "test": {"state": ""\|"running"\|"ok"\|"error", "count", "first", "error"}}], "problems": [text]}`; `plugins` is `[]` while the switch is off; `available` is false without the plugin program (demo) |
| `policyJson` | string | the organisation's policy, see "Policy, network and support bundle" below |
| `netJson` | string | own certificate authorities and proxy, see below |
| `supportJson` | string | state of the support bundle, see below |
| `updateVersion`, `updateUrl` | string | a newer version (`0.2.0`) and its release page on GitHub; both `""` when none, when the check is off or when the notice was dismissed |
| `fontScale` | int | scale of all text and spacing in percent, 80 to 200 (default 100); `setUi("fontScale", n)`. QML binds `Theme.scale` to `fontScale / 100`; every size derives from it (`Theme.px(n)`) |
| `compact` | bool | compact view (denser rows and messages, smaller avatars); `setUi("compact", ...)` |
| `showAbbr` | bool | show the account abbreviation next to its colour dot in the list; `setUi("showAbbr", ...)` |
| `split` | bool | split view on; shown only when the window is wide enough (`Theme.splitBelow`); `setUi("split", ...)` |
| `splitRatio` | int | share of the width of pane 0 in percent, 25 to 75 (default 50); `setUi("splitRatio", n)` |
| `formatBar` | bool | the formatting bar above the composer is shown (default) or hidden; `setUi("formatBar", ...)`; see `docs/formatting.md` |
| `sendMode` | string | `enter` (Enter sends, Shift+Enter breaks the line; default) or `ctrl-enter` (Ctrl+Enter sends, Enter breaks the line); Ctrl+Enter sends in both; `setUi("sendMode", ...)` |
| `reducedMotion` | string | `system` (default), `on`, `off`; `setUi("reducedMotion", ...)` |
| `motionReduced` | bool | animations are off: `reducedMotion` is `on`, or `system` and the desktop asks for it (KDE `AnimationDurationFactor=0`, GTK `gtk-enable-animations=false`, read at start). QML binds `Theme.reducedMotion` to it |
| `second` | string | JSON of the conversation in pane 1, `""` for none: `{"key","accountId","convId","title","accountName","accountColor","accountAbbr","accountState","level","capLinkPreviews","processState","processText","hasOlder","loadingOlder"}` |
| `focusedPane` | int | 0 or 1, the pane the person works in |
| `searchJson` | string | result of the last `search`, `""` for none: see "Message cache and search" |
| `conversationsMore` | bool | some account's conversation list goes on beyond what is loaded (the list says so at its end); `docs/conversations.md` |
| `convSearchJson` | string | the title search over the conversations, `""` for none: `{"query", "running", "server", "asked", "narrow", "failed", "hits": [{"key", "accountId", "convId", "title", "kind", "accountName", "accountColor", "accountAbbr", "fromServer"}]}`; `server`: some account's service can search, `asked`: it was asked for this query, `running`: an answer is still missing, `narrow`: a service gave as many hits as asked for (there may be more; the person is told to type more), `failed`: the labels of the accounts whose service search failed (the list says so and offers to search again; it does not claim "no hits"). `hits` are those the services found that were not loaded (`fromServer`), then up to 8 loaded conversations |
| `cacheJson` | string | state of the message cache per account (settings page): see "Message cache and search" |
| `jumpMessage` | string | id of a message to scroll to in the selected conversation, `""` for none; set by `openMessage`, cleared by `clearJump` |
| `currentProcessState` | string | the background process of the selected conversation's account, as `AccountsModel.processState`; `""` without a process |
| `currentProcessText` | string | the plain-language message about that process, `""` while it runs |
| `currentHasOlder` | bool | older messages of the selected conversation can be loaded (`loadOlder`) |
| `currentLoadingOlder` | bool | older messages are being loaded |
| `screenshotSpec` | string | JSON of the `--screenshot` hook, `""` in normal runs (see below) |

## Models

All are `QAbstractListModel` singletons with proper row insert/remove/dataChanged
signals (a row is identified by its first role; order changes are done by
removing and inserting). Use them as `model:` of a `ListView`/`Repeater` and
read roles as `required property` names. Besides the standard API each model has
`rowCount()` and `idAt(row) -> string` (the first role of that row, `""` when out
of range). They fill lazily when QML first touches them.

### `AccountsModel` (order: as added)

| Role | Type | Meaning |
|---|---|---|
| `accountId` | string | |
| `backend` | string | backend id (`corp`, ...) |
| `name` | string | display name from the backend |
| `label` | string | user's name for the account, never empty |
| `color` | string | `#rrggbb` |
| `abbr` | string | 1 to 3 characters |
| `areaId` | string | `""` = no area |
| `kind` | string | `work`, `personal` |
| `state` | string | account state |
| `errorText` | string | translated reason when `state` is `blocked`, else `""` |
| `presence` | string | presence of this account |
| `level` | string | protection level of the account's connection |
| `unread` | int | unread of this account (muted conversations not counted) |
| `allowUnprotected` | bool | the person allowed unprotected connections |
| `readReceipts`, `typingIndicator` | bool | privacy settings of this account |
| `capCalendar`, `capCalls`, `capReactions`, `capAttachments`, `capReadReceipts`, `capTypingIndicator`, `capPresence`, `capLinkPreviews` | bool | capabilities |
| `syncOut`, `syncIn` | bool | status sync: share the status set on this account / follow the status set on others (both default false) |
| `processState` | string | the account's background process (each account runs in its own `whinchat-host` process, `docs/ipc.md`): `starting`, `running`, `restarting`, `failed`, `stopped`; `""` when the backend runs inside the app (demo, `--in-process`) |
| `processText` | string | translated, plain-language message about the process; `""` while it runs (for `restarting` it names the seconds until the next try and the attempt, for `failed` that the account sends and receives nothing until a restart) |
| `processTip` | string | translated tooltip: restarts since the app started, and for `failed` the supervisor's reason |
| `processRestarts` | int | restarts since the app started |
| `capVerification` | bool | the backend can verify devices and people by comparing emoji (`Capabilities::device_verification`); the account settings then offer "Verify device", conversations a people list |
| `capKeyBackup` | bool | the backend offers the opt-in backup of the encryption keys (`Capabilities::key_backup`); the account settings then have a "Key backup" section |
| `callsPrivatePeers` | bool | calls of the account accept candidates of the other side in a private network (`setCallsPrivatePeers`; default off, never exported; `docs/calls.md`) |
| `sandboxSummary` | string | the host's sandbox as one translated sentence (class of the host's report: active, files only, system calls only, unsupported, off, developer switch; never raw paths, ports or the log line); `""` while the host has not reported (the account settings then show "not reported yet") |

### `AreasModel` (order: as created; without "All")

`areaId`, `name`, `unread` (int, sum of its accounts), `accountCount` (int).

### `ConversationsModel`

The merged list of the selected area (`currentArea`; All = every account),
newest first. Blocked accounts contribute nothing.

| Role | Type | Meaning |
|---|---|---|
| `key` | string | conversation key |
| `accountId`, `convId` | string | |
| `title` | string | already translated for the notes chat |
| `kind` | string | conversation kind |
| `preview` | string | |
| `lastActivityMs` | double | ms since epoch, 0 = unknown |
| `unread` | int | |
| `muted` | bool | muted by the service or on this computer (`Comfort`) |
| `markedUnread` | bool | "Mark as unread": a dot until the conversation is opened (`Comfort`) |
| `accountColor`, `accountAbbr`, `accountName` | string | colour, abbreviation and label of its account (show the badge only when more than one account exists) |
| `level` | string | protection level (conversation data when fetched, else account data) |
| `stale` | bool | the account's background process does not run, so the row may be out of date: it stays in the list, dimmed and with a restart icon |

### `MessagesModel`

Messages of the selected conversation, **oldest first**. Appended messages
arrive as a row insert at the end, a confirmed local message as `dataChanged`,
selecting another conversation removes all rows and inserts the new ones.

`id`, `sender`, `text`, `sentAtMs` (double, 0 = unknown), `fromMe`, `pending`
(sent, not yet confirmed), `failed`, `externalUnlocked` (bool: the person
unlocked external content of this message; see "External content"), `cached`
(bool: the row comes from the local cache and has not been confirmed by the
service in this session; the account is offline).

Roles of the message functions (see "Messages: ..." below): `html` (the text as safe
rich text, `""` when there is none: show `text`), `plain` (the text without markup,
for screen readers and copying), `edited`, `deleted` (a tombstone the backend kept:
show "deleted", no actions), `replyJson` (`{"id","sender","preview"}` of the quoted
message, `""` for none), `reactionsJson` (`[{"emoji","count","mine"}]`),
`attachmentsJson` (`[{"id","name","size","mime","kind","voice","thumb"}]`: `name` is already
cleaned, `size` is -1 when unknown, `kind` is `image|video|audio|document|other`,
`voice` says it is a voice message (audio in Ogg, `docs/media.md`) and gets the voice card,
`thumb` says a preview can be fetched), `mentionsJson` (`[{"label","id"}]`, the
people of the text as the composer keeps them for an edit), `pgpJson` (`""` for a message
without an OpenPGP block, else `{"state","hash","outside","signature","key","fingerprint","kind","wrong"}`,
see `docs/pgp.md`; with the feature on, `text`, `html` and `plain` hold the plaintext of a message
that was read, and nothing of the armor), `convoJson` (`""` for a plain message, else
`{"mentionsMe","replies","threadRoot"?,"poll"?}`: `replies` is how many shown messages answer in the
thread this message roots, `threadRoot` the root of the thread an answer belongs to, `poll` is
`{"question","multiple","closed","total","options":[{"id","text","votes","mine"}]}`; see
`docs/conversations.md`), `firstNew` (bool: the line "New" goes above this message, at most one
row; `docs/comfort.md`, "Catch up quickly").

Older history: the model holds the newest page first (50 messages). While
`currentHasOlder` (or `second.hasOlder` for pane 1) is true and the list reaches its
top, QML calls `loadOlder(accountId, convId)`; the next older messages arrive as row
inserts at index 0 (in chunks of up to 100, the first chunk shown before the rest
arrived) and `currentLoadingOlder` is true meanwhile. The list keeps the row the
person looks at in place (`MessageView.qml`). `hasOlder` turns false when the backend
returned fewer messages than asked for. At most 10 000 messages are held per pane.

### `SecondMessagesModel`

The same roles as `MessagesModel`, for the conversation of pane 1 (empty without
a second pane). The conversation's header data is in `App.second`.

### `WindowMessagesModel`

Not a singleton: one instance per chat window (`ChatWindow.qml`), with the same roles as
`MessagesModel`. `attach(id)` binds it to the window `id` of `Windows`; `idAt(row)` as the other
models. The conversation's header data is the entry of the window in `Windows.stateJson`.

### `TrafficModel`

Outgoing connections of the last 24 hours, **newest first**; never content.
`seq` (int, unique), `timeMs` (double), `host`, `feature`, `category` (data
category), `bytesOut`, `bytesIn` (double), `accountId`, `accountLabel`,
`accountColor`.

### `DataSheetModel`

The data sheet of the account `App.dataSheetAccount`; load with
`App.loadDataSheet(accountId)`. Order as the backend reports it.
`feature` (key), `hosts` (joined with `, `), `categories` (comma separated data
categories), `thirdParty` (bool), `optional` (bool: the person can switch it
off), `enabled` (bool: reflects the privacy settings; non-optional rows are
always `true`), `note` (a text key shown instead of the general hint of an
optional row, or empty; today only Matrix read receipts, which still go to the
homeserver as a private receipt).

## `App` invokables

Fire and forget unless a return type is given. Unknown ids are ignored.

### Texts

| Call | Effect |
|---|---|
| `tr(key, revision) -> string` | Fluent text; the key itself when missing |
| `trArgs(key, argsJson, revision) -> string` | with arguments, `{"n": 3}` |

### Sign-in and accounts

| Call | Effect |
|---|---|
| `beginPasswordSignIn(backendId, server, user, password)` | adds an account of a backend with `needsPassword` (Matrix). The password goes to the backend once, in this call (`Backend::sign_in_with_password`); the core does not keep it, print it or put it in any property, and the form empties its field at once. A wrong password or server ends in `signInState` `failed` with the error text, like `beginSignIn`; success gives `done` and `lastAddedAccount`. A backend without `needsPassword` fails with `Unsupported` |
| `beginStepwiseSignIn(backendId)` | adds an account of a backend with `stepwise` (Telegram): `Backend::begin_sign_in`, then `signInState` is `step` and `signInStep` names the first input (`phone`). Failure ends in `failed`: `SignInBlocked` (not set up: no API id and hash, or a step the backend does not offer) shows a text that names `docs/telegram.md`, `Unsupported` (TDLib not found) a text that says so. A backend without `stepwise` fails with `Unsupported` |
| `continueSignIn(input)` | the input of the current step (`Backend::continue_sign_in`); at the `code` step the input `resend` asks for the code again (the form offers that once `signInInfo.resendAt` has passed). It travels as a `Password` (prints as nothing), goes to the backend once and is dropped; it is not kept in the state, a property, a log, the traffic log or a file, and the form empties its field at once. The answer is the next `signInStep`, or `done` with `lastAddedAccount`. A wrong input (`InvalidInput`), a flood wait (`RateLimited`) or no network keep the same step with an error text; any other error ends the sign-in in `failed`. An input while another is under way, or without a sign-in, is ignored. `cancelSignIn` ends it at any step |
| `startVerification(accountId)`, `startPersonVerification(accountId, personId)`, `acceptVerification(accountId)`, `confirmVerification(accountId, matches)`, `cancelVerification(accountId)`, `closeVerification()` | verification of a device or person, see "Verification of devices and people" |
| `loadMembers(accountId, convId)`, `closeMembers()` | the people list, see "People of a conversation" |
| `refreshKeyBackup(accountId)`, `enableKeyBackup(accountId)`, `restoreKeyBackup(accountId, key)`, `closeKeyBackup()`, `takeRecoveryKey(accountId)` | the key backup, see "Key backup" |
| `beginSignIn(backendId, kind, browser, server)` | adds an account. `kind`: `personal`, `work` (or `""` for backends without a choice). `browser`: false = device code, true = browser address flow. `server`: server address for backends with `needsServer`, else `""`. Sets `signInState` |
| `completeSignIn(address)` | browser flow: the address the person pasted; device code: `""` |
| `cancelSignIn()` | back to `idle`; the half-created account is dropped |
| `signOut(accountId)` | signs the account out at the backend and removes it |
| `renameAccount(accountId, label)` | 1 to 64 characters, trimmed; empty = ignored |
| `setAccountColor(accountId, color)` | `#rrggbb`, anything else ignored |
| `setAccountAbbr(accountId, abbr)` | 1 to 3 characters, trimmed, upper-cased |
| `setAccountArea(accountId, areaId)` | `""` = no area |
| `setAllowUnprotected(accountId, allowed)` | QML shows the warning dialog first; then the connection is retried |
| `setReadReceipts(accountId, on)`, `setTypingIndicator(accountId, on)` | privacy per account |
| `setCallsPrivatePeers(accountId, on)` | calls: peers in a private network (the switch on the account page, shown with `capCalls`) |
| `setPresence(accountId, name)` | own presence; `accountId` `""` = all accounts that can show one (`capPresence`, not blocked, status not switched off; the others are skipped without an error) |

### Background processes and older messages

| Call | Effect |
|---|---|
| `restartProcess(accountId)` | starts the account's background process again now (the button of the account settings after `failed`); ignored without a process |
| `loadOlder(accountId, convId)` | loads the next older messages of a conversation that is shown in a pane; ignored while one step runs, when nothing older exists, or at 10 000 messages |

### Areas

| Call | Effect |
|---|---|
| `createArea(name) -> string` | returns the new `areaId` (`""` for an empty name); 1 to 48 characters |
| `renameArea(areaId, name)` | |
| `deleteArea(areaId)` | its accounts become unassigned; if selected, `currentArea` becomes `""` |
| `selectArea(areaId)` | `""` = All |

### Conversations

| Call | Effect |
|---|---|
| `selectConversation(accountId, convId)` | `convId` `""` deselects. Loads the history, calls `mark_read` at the backend, zeroes the unread locally, fetches the conversation's security info |
| `selectSecond(accountId, convId)` | opens a conversation in pane 1 and works in that pane (`focusedPane` 1). `convId` `""` closes pane 1 (pane 0 is worked in again). Refused for an unknown or blocked conversation and for the one of pane 0. Loads the history like `selectConversation`; `mark_read` only while pane 1 is the focused one |
| `focusPane(n)` | the person works in pane `n` (0, or 1 when a second conversation is open). Its conversation counts as read now: unread zeroed and `mark_read` called when it had unread messages. `selectConversation` focuses pane 0, `selectSecond` pane 1 |
| `sendMessage(accountId, convId, text)` | to that conversation, from its account; ignored when it is not shown in a pane any more (a draft never goes to another one) |
| `unlockExternal(accountId, convId, messageId)` | the person clicked "load" for this message (memory only) |
| `externalContentAllowed(accountId, convId, messageId) -> bool` | `true` when `loadExternalOnClick` is off or the message is unlocked |

### Security and privacy

| Call | Effect |
|---|---|
| `securityDetails(accountId, convId) -> string` | JSON for the details dialog, see below; `convId` `""` = the account's connection |
| `setRequireQuantumSafe(on)`, `setLoadExternalOnClick(on)`, `setNotificationHideContent(on)` | global, saved in `gui.json` |
| `loadDataSheet(accountId)` | fills `DataSheetModel`, sets `dataSheetAccount` |
| `setFeatureEnabled(accountId, feature, enabled)` | only for `optional` rows; pushed to the backend; updates `DataSheetModel` |
| `clearTrafficLog()` | |
| `deleteAllLocalData()` | signs out every account, deletes every local file Whinchat wrote and returns to the empty first-run state (`signedIn` false). That includes the cache and the download history. A path outside the allowed directories, an account that cannot be signed out or a profile that cannot be removed stops it with an error before any file is deleted. QML confirms first |

### Status sync, settings export and import, updates

| Call | Effect |
|---|---|
| `setSyncOut(accountId, on)`, `setSyncIn(accountId, on)` | status sync switches of one account (see "Status sync"); saved in the account store |
| `exportSettings(path)` | writes the settings file at the absolute `path` (private file); `backupJson` becomes `exported` or `failed` |
| `exportSettingsEncrypted(path, passphrase)` | writes the settings as an age file under the passphrase (at least 12 characters; the core checks it again); `backupJson` becomes `exported-encrypted` or `failed` (`weak-passphrase`, `write`) |
| `passphraseStrength(text) -> int` | 0 (empty), 1 (too short or weak), 2 (good), 3 (strong); only a hint for the dialog, the core decides |
| `previewImport(path)` | reads and checks the file, changes nothing; `backupJson` becomes `preview` (with the items), `passphrase` (an age file waits for its passphrase; `costMib` > 0 when its key needs more than 256 MiB of memory, which the dialog asks the person to allow) or `failed` (`work-factor` above 1 GiB, before any passphrase) |
| `importPassphrase(passphrase, costAgreed)` | opens the waiting age file; `costAgreed` allows a file of up to 1 GiB (without it the core refuses more than 256 MiB with `work-factor`); `backupJson` becomes `preview`, or `passphrase` again with `error` `wrong-passphrase`, or `failed` |
| `setImportSection(name, on)` | switches one part (`settings`, `areas`, `accounts`) of the preview on or off; `backupJson` is a new preview |
| `applyImport()` | applies the previewed file (the parts that are on) in one step; keeps the previous state for `undoImport`; `backupJson` becomes `applied` or `failed` (`nothing-selected` when every part is off) |
| `cancelImport()` | drops the preview |
| `undoImport()` | takes the last import back (once) |
| `signInAs(accountId)` | the next sign-in of that placeholder's backend (and server) fills the placeholder (label, colour, area, choices) instead of making a new entry; open the add-account view after it |
| `removePlaceholder(accountId)` | removes a placeholder; a running account is never touched |
| `setCheckUpdates(on)` | the opt-in of the update check; `loadDataSheet("app")` and `setFeatureEnabled("app", "updates", on)` do the same from the data sheet |
| `dismissUpdate()` | hides the notice of the shown version |
| `setPluginsEnabled(on)` | the master switch of the plugins; off ends every plugin process |
| `setPluginEnabled(name, on)` | switches one plugin on or off (a new plugin is off; bound to its module hash) |
| `grantPlugin(name, permission, hosts)` | the person agreed after the dialog listed `hosts` (comma separated); refused when the manifest's hosts differ now |
| `revokePlugin(name, permission)` | takes a permission back; effective at the next call |
| `testPlugin(name)` | for a plugin whose hosts are all `.invalid` names: a search for "cat" through the plugin process and the broker with a built-in mock provider (no network); the result is `test` in `pluginsJson` |
| `setProxy(mode, url, user, password, noProxy)` | mode `system`, `direct` or `manual`; the password is kept in the keyring, empty keeps the stored one; a result in `netJson.error` |
| `addCaFile(path)`, `removeCa(fingerprint)` | adds a PEM file of root certificates (a `file://` URL is accepted) or removes an authority |
| `writeSupportBundle(folder, includeHosts)` | writes `whinchat-support-<time>.tar.gz` into the folder; state in `supportJson` |
| `retryPlugin(name)` | forgets the failures of a plugin; `rescanPlugins()` reads the plugin folder again |

### Link previews

`LinkPreviews` is a QML singleton beside `App` (`bridge/linkpreviews.rs`, mock in
`tools/qml-preview`). Call `init()` once from `Main.qml`. Details: `docs/link-previews.md`.

| Member | Meaning |
|---|---|
| `enabled` (bool) | the master switch (Settings > Privacy); default on, which only offers the button |
| `revision` (int) | grows when a preview or the switch changed; pass it as the second argument of `stateJson` so that bindings refresh |
| `hostOf(url)` | the host a click contacts first, `""` when the link cannot be previewed (not https, an IP address, ...) |
| `stateJson(url, revision)` | `{"state","host",...}`; `state` is `off` (switch off), `none` (no preview possible), `idle` (not asked), `loading`, `done` or `failed`. `failed` has `error` (`fetch`, `blocked`, `address`, `limit`, `parser`, `empty`; the text is `preview-error-<error>`); `done` has `title`, `description`, `site`, `pageHost`, `imageHost` and `image` (a `data:image/png` URL, or absent) |
| `request(url)` | the click on "Preview": **the only call that fetches** |
| `dismiss(url)` | closes the result of a link |
| `setEnabled(on)` | the switch; the data sheet row `link-previews` toggles the same |

A card is shown for the first 3 links of a message that has no preview of its own (a backend
with `capLinkPreviews` keeps its server-side previews and gets no card). The data sheet of the
program (`app`) lists `link-previews` with the hosts `*` ("the server of a link you clicked").

## Crash reports

`CrashReports` is a QML singleton (`bridge/crashreports.rs`, page `SettingsCrashReports.qml`).
Call `init()` and `setQtVersion(Qt.version)` once from `Main.qml`. Details: `docs/crash-reports.md`.

| Member | Meaning |
|---|---|
| `settingsJson` | `{"allowed","keepLocal","includeHosts","uploadUrl","uploadHost","retentionDays","count"}`; `allowed` is false under a policy |
| `reportsJson` | `[{"id","timeMs","component","size"}]`, newest first |
| `reviewJson` | `{"open":false}` or `{"open":true,"id","fields":[{"key","value","optional","included"}],"text","phase","error","uploadHost","canSend"}`; `phase` is `idle`, `sending`, `sent` or `failed` (then `error` is `url`, `body`, `status` or `network`); `text` is exactly what *Send* posts |
| `setKeepLocal(on)`, `setIncludeHosts(on)`, `setRetentionDays(n)` | the settings (`crash-reports.json`) |
| `setUploadUrl(text)` | returns `""` when taken (empty clears it) or the key of the reason (`long`, `invalid`, `https`, `credentials`, `query`, `host`; text `crash-url-error-<key>`) |
| `openReview(id)`, `closeReview()` | the review dialog's state; `openReview` is false for an unknown id or under a policy |
| `setField(key, on)` | ticks an optional field (`stack`, `log_tail`, `states`, `hosts`); the text is made again |
| `reviewText()`, `saveReview(path)` | for *Copy* and *Save as file* (an absolute path the person chose) |
| `send()` | the click on *Send*: one request with the bytes of the review; does nothing without an https address |
| `deleteReport(id)`, `deleteAll()` | delete (QML confirms "all" first) |

Field labels are `crash-field-<key>` with `_` written as `-`.

## Message cache and search

| Call | Effect |
|---|---|
| `search(query, filtersJson)` | full-text search over the cache of all accounts; only for 3 or more characters (shorter clears); the answer arrives in `searchJson`; an older answer never replaces a newer one |
| `clearSearch()` | `searchJson` and `convSearchJson` become `""` |
| `loadMoreConversations()` | the list was scrolled near its end: the next page of every account that has one (one request per account at a time); nothing without `conversationsMore` |
| `searchConversationsOnServer(query)` | asks the services of the accounts with `conversation_search` for conversations whose title matches (3 or more characters, else it clears); `search` already fills `convSearchJson` with the loaded matches, without a request |
| `searchWho(query, accountsJson)` | returns the people the search can filter by as JSON text (not a property): `[{"id","name","messages","merged","idents":[{"accountId","person","accountName","accountColor","accountAbbr"}]}]`, at most 30, most messages first. `query` is a part of a name (the writer's or the contact's); `accountsJson` a JSON list of account ids that narrows the list (`[]` or invalid: all). A contact the person joined shows once with all its identities; `"[]"` without a cache |
| `openMessage(accountId, conversationId, messageId)` | selects the conversation (in the pane you work in) and sets `jumpMessage` to the id; the cached neighbours are merged into the history so that the row exists |
| `clearJump()` | after QML scrolled to it |
| `setCacheRetention(accountId, value)` | `off`, `7d`, `30d`, `1y`, `forever`; `off` deletes the cache of the account at once; unknown values are ignored |
| `clearCache(accountId)`, `clearAllCaches()` | delete the cached messages (keys stay); QML confirms "clear all" first |
| `refreshCache()` | recomputes `cacheJson` (sizes); call when the settings page opens |
| `rotateLocalKeys()` | gives the cache and the drafts new encryption keys (re-encrypts them); QML confirms first; the outcome is `cacheJson.rotation` |

### Misc

| Call | Effect |
|---|---|
| `init()` | call once from `Main.qml` (`Component.onCompleted`) |
| `setLanguage(code)`, `setTheme(name)` | saved in `gui.json`; an unknown value is ignored |
| `setUi(key, value)` | one display or input choice, saved in `gui.json`: `fontScale` (clamped to 80..200), `splitRatio` (25..75), `compact`, `split`, `showAbbr` (`true`/`false`), `sendMode` (`enter`, `ctrl-enter`), `formatBar` (`true`/`false`), `firstStartDone` (`true`/`false`), `reducedMotion` (`system`, `on`, `off`); an unknown name or invalid value is ignored |
| `setAccent(color)` | `#rrggbb` (`#rgb` and a missing `#` are accepted), `""` resets; saved in `gui.json` as `accent`; an invalid value is ignored |
| `whatsNew()` | the built-in "What's new" list of the help as a JSON array of texts (from `crates/whinchat-gui/data/whatsnew.md` and its `.de`/`.fr` versions, compiled in; no file or network access) |
| `manual(query, markBg, markFg)` | the built-in user manual in the language of the program, as JSON sections with the hits of `query` marked (see "First start and help") |
| `versionText()` | the version and build of the program, as `whinchat --version` prints them (`0.1.0 (1a2b3c4d5e6f)`); Settings > General shows it |
| `themeJson(id)` | the JSON text of a built-in theme file, `""` for an unknown id (returns a value; `Main.qml` binds it to `Theme.themeText`) |
| `clearError()` | |

## Message cache and search

The cache is described in `docs/cache.md` (encrypted, local only). The GUI sees
only these parts. Both JSON values are objects, parsed with `Util.parseObject`.

`searchJson`:

```json
{"query": "text", "building": false, "total": 3,
 "hits": [{"accountId": "", "accountName": "", "accountColor": "#rrggbb", "accountAbbr": "",
           "convId": "", "convTitle": "", "messageId": "", "sender": "", "sentAtMs": 0,
           "fromMe": false, "snippet": "plain <b>match</b> text"}]}
```

`total` counts all hits, `hits` holds the best 50, ranked. `snippet` is escaped
(`&lt;`, `&gt;`, `&amp;`) with `<b>` around matches: show it with `Text.StyledText`.
`building` is true while the index is still being built.

`filtersJson` (argument of `search`), all keys optional:

```json
{"accounts": ["id"], "area": "area-id", "conversation": {"accountId": "", "convId": ""},
 "sender": "name part", "people": [{"accountId": "", "person": ""}],
 "fromMs": 0, "toMs": 0, "hasAttachment": false, "attachmentKind": "image"}
```

`people` (at most 64) names identities as `searchWho` returned them; the result holds the
messages of any of them, and a list that names nobody the index knows gives no hits.
`fromMs`/`toMs` are inclusive local times (the date picker sends the first millisecond of
the first day and the last of the last day); a start after the end gives no hits. A
time that is not a positive whole number is no limit. `attachmentKind` is `image`, `audio`,
`video`, `document`, `archive` or `other` (anything else is no limit) and implies
`hasAttachment`. The core cuts every list and text to a bound (`core/cache/filters.rs`).

`cacheJson`:

```json
{"available": true, "building": false, "indexed": 0, "retentions": ["off", "7d", "30d", "1y", "forever"],
 "accounts": [{"accountId": "", "retention": "30d", "state": "ok", "bytes": 0, "messages": 0}]}
```

`rotation` is the outcome of the last key rotation in this run: `none`, `running`, `ok` or
`failed` (the old key stays in use and the rotation is repeated at the next start).
`available` is false when the application has no cache (demo mode, no keyring
store). `state` per account: `ok`, `off` (retention off), `no-keyring` (no
system keyring, the cache is off for this account), `altered` (a file was
changed on disk), `rolled-back` (the files are older than the keyring says),
`write-failed` (the disk refused a write; messages stay in memory and are written again later).
Hint text for a state other than `ok` and `off` must be visible on the page.

Offline reading: while an account's state is not `connected`, the history and the
conversation list of its conversations come from the cache and `MessagesModel`
rows carry `cached: true`. The composer is disabled with a hint; sending does
nothing. When the account connects the live data is merged by message id.

Sign-out, removing an account and `deleteAllLocalData()` delete the cache
directories and the keys of the accounts concerned.

These two properties are the exception to "no JSON lists" below: results of
a search are not a model because a new answer replaces the whole list and
never changes row by row.

## Status sync

Optional transfer of a presence change to other accounts. Per account two
switches, both off by default (`syncOut` "share my status with other accounts",
`syncIn` "follow the status of other accounts"; stored in the account store,
version 2). When the person sets a presence on account A (`setPresence` with an
account id; `available`, `busy`, `dnd`, `away`, `brb`, `offline` or `auto`), A
shares and B follows, then B gets the same presence. Accounts whose backend
cannot set a presence (`capPresence` false) or that are blocked are skipped. A
change that came from the sync is never passed on (so A to B to A cannot
happen), presence events of the backend for an account whose presence the core
set less than 10 s ago are ignored as echoes, and a target takes at most 10
sync writes per minute. A change for all accounts (`setPresence("", ...)`),
a status for several accounts (`Focus.share`) and a status changed outside Whinchat are never
shared. A failed sync write is
quiet. Show the switches only for accounts with `capPresence`.

## Settings export and import

`exportSettings(path)` writes a JSON file: `"format": "whinchat-settings"`,
`"version": 1`, `gui` (language, theme, accent and the privacy defaults),
`areas`, and per account `ref`, `backend`, `server`, `label`, `abbr`, `color`,
`area`, `allowUnprotected`, `readReceipts`, `typingIndicator`,
`disabledFeatures`, `syncOut`, `syncIn`. It never holds tokens, passwords,
keys, caches, messages, the traffic log or profile directories (an allow list
in the exporter and a test that scans an export). The opt-in of the update
check is not exported either: nothing that sends data is switched on by a file.

An import reads at most 256 KiB, accepts only `version` 1 (a newer one is
refused), ignores unknown keys and skips what is broken. Nothing changes until
`applyImport`. Rules: the GUI settings and the areas of the file replace the
local ones; accounts are merged (matched by the id they had, else by backend,
server and label), never removed and never signed out; an account that is not
there yet becomes a placeholder, signed out and waiting for a sign-in
(`placeholdersJson`), because no credential ever comes from a file;
`allowUnprotected` is taken from a file only to switch it off.

`backupJson`:

```json
{"state": "idle", "error": "", "file": "in.json",
 "counts": {"added": 2, "changed": 3, "removed": 1}, "policyRefused": 0, "canUndo": false,
 "items": [{"group": "settings", "name": "theme", "change": "changed", "from": "system", "to": "dark", "fields": ""},
           {"group": "accounts", "name": "Work", "change": "changed", "from": "", "to": "", "fields": "label,color"}]}
```

`state`: `idle`, `exported`, `exported-encrypted`, `passphrase`, `preview`, `applied`, `undone`,
`failed` (then `error`: `unreadable`, `too-big`, `not-ours`, `too-new`, `no-backup`, `write`,
`need-passphrase`, `wrong-passphrase`, `weak-passphrase`, `age-format`, `work-factor`, `corrupt`,
`resources`, `nothing-selected`; text `settings-io-error-<error>`). Every view carries a `seq`
that grows, so two equal answers (a second wrong passphrase) still change the property. A
property change signal fires before the properties computed from it are updated: read `view.state`
in the handler, not a binding derived from it. `facts` (only with a preview): `encrypted`,
`fileVersion`, `currentVersion`, `unknown` (entries this version ignores) and `unknownNames`
(at most 8), `sections` (`[{name, on, changes}]`, `name` as `group` below). `group`: `settings` (`name` is the setting
in kebab case, text `settings-io-key-<name>`), `areas`, `accounts` (`fields`
is a comma separated list from `new`, `label`, `abbr`, `color`, `area`,
`privacy`, `policy`, `sync`, `loosened`; text `settings-io-field-<f>`; a `settings` item that makes a
setting less private carries `loosened` too). `change`: `added`,
`changed`, `removed`. `policyRefused` counts accounts that asked for
unprotected connections in the file and did not get them. Before an import is
applied the previous state is written to `settings-backup.json` in the data
directory (private); it stays until the next import and serves `undoImport`
once. If it cannot be written, nothing is applied. Encrypted files, passphrase rules, work-factor
limits and migration: [backup.md](backup.md).

## Panic lock and tracker remover (`Privacy` singleton)

`Privacy` is a QML singleton beside `App` (`bridge/privlock.rs`). It owns no state; it mirrors
`Core::privacy_view()` and sends `Command::Privacy(PrivacyCommand)`. What each feature
protects and does not protect is in [privacy-features.md](privacy-features.md).

| Property | |
|---|---|
| `locked` | the lock is on; the lock screen covers the window and the models are empty |
| `revision` | grows with every change of the view (QML rebinds on it) |
| `panicShortcut` | the key combination in Qt's text form (`Ctrl+Alt+L`) |
| `viewJson` | `hasPassphrase`, `retryInMs`, `unlockError` (`""`, `wrong`, `wait`), `passphraseResult` (`""`, `set`, `removed`, `wrong`, `short`, `wait`), `rotationResult`, `keyRotationAvailable`, the five flags `wipeCacheOnLock`, `rotateOnUnlock`, `disconnectOnLock`, `stripTracking`, `stripDisplay`, `trackerParams`, `trackerIsDefault` |

| Invokable | |
|---|---|
| `init()` | starts the mirror |
| `panicLock()` | locks at once; the command palette and the tray call the same core function (`Core::panic_lock()`) |
| `unlock(passphrase)` | empty passphrase when none is set; the answer comes through `viewJson` |
| `setPassphrase(current, next)` | empty `next` removes it |
| `setFlag(name, on)` | one of the five flags |
| `setShortcut(sequence)` | rejected unless it has Ctrl, Alt or Meta, or is F1 to F12 |
| `setTrackerParams(json)`, `resetTrackerParams()` | the list of parameter names |
| `cleanLink(url)` | JSON `{url, removed, unwrapped, changed}`; unchanged when `stripTracking` is off |
| `displayHtml(html, revision)` | the message html with cleaned links when `stripDisplay` is on |

While locked the core accepts only `Command::Privacy` and the window-state commands of the
notifier; `snapshot()` and the row accessors are empty. The tray menu has the entry `tray-lock`
(`TrayEvent::Lock`). Other parts of the core can listen with `Core::add_lock_hook` and offer a
key rotation with `Core::set_key_rotator` (called on unlock when the person chose it).

## Notifications, tray and unread number

The core decides about notifications (`core/notify.rs`, plain logic with an injected clock,
unit-tested without sleeping); the desktop shows them (`core/desktop.rs`). A message of someone
else produces a notification unless one of these holds: it is the person's own message, the
conversation is muted (the backend's flag), the account is blocked, the conversation is open in
the pane the person works in and the window is shown and active (`windowActive`), notifications
of the account's area are off, the account's own presence is `dnd`, a manual pause lasts, or a
do-not-disturb rule of the area covers the moment. Nothing is shown for what is skipped, and a
skipped message does not count toward the limits.

- **What is shown.** Title: the conversation (the sender when the conversation is not in the
  list yet). Body: the text, in groups and channels `Sender: text`, at most 200 characters, line
  breaks flattened. With "hide content" (the global switch `notificationHideContent` or the one
  of the area) the body is the generic text `notify-new-message`. The icon is the application
  icon. A click (the default action) selects the conversation (`account|conversation` is the
  action target) and asks the window to show itself (`showRequest`). The notification of a
  conversation has one id, so a new one replaces the old; opening or reading the conversation
  withdraws it.
- **Limits.** One notification per conversation per 3 seconds (the newest message waits for its
  turn and replaces the shown one), at most 10 a minute; what the limit held back becomes one
  notification `N new messages` once the minute has room again. A 5 second timer in the core
  releases waiting notifications and ends a pause.
- **Areas.** A conversation belongs to the area of its account; an account without an area, and
  an area without settings of its own, follow "All" (area id `""`). Changing anything for an area
  gives it its own settings (a copy of "All" first); `resetArea` takes them back. Per area:
  `enabled` (default on), `hideContent` (default off) and `schedule`, a list of rules
  `{"days": [1..7], "start": "22:00", "end": "07:00"}` (Monday is 1, local time of the computer;
  an end that is not after the start runs over midnight into the next day, so a rule on Friday
  22:00 to 07:00 covers the night to Saturday; at most 16 rules; a rule needs a day and start
  different from end). Deleting an area deletes its settings.
- **Pause.** `pause("30m" | "1h" | "tomorrow" | "off")`; "tomorrow" ends at 08:00 local time the
  next morning. It is not saved (a restart ends it). `pausedUntilMs` is the end, 0 when none.
- **Saved.** In `gui.json` the key `notifications`: `{"version": 1, "closeToTray": false, "all":
  {"enabled", "hideContent", "schedule": [...]}, "areas": [{"id", "enabled", "hideContent",
  "schedule"}]}` (area ids are values, so every key has a fixed name). A missing or wrong value is
  the default, a newer `version` reads as the defaults. The settings export carries the whole
  object (it holds no secret and no content); an import shows it as one changed setting
  `notifications` (text `settings-io-key-notifications`).
- **Sink.** `NotificationSink` (`send`, `withdraw`, `unread`, `on_activate`) is the only way out.
  The real one (Linux) uses the portal `org.freedesktop.portal.Notification` and falls back to
  `org.freedesktop.Notifications` where the portal is absent or refuses; it also emits the
  `com.canonical.Unity.LauncherEntry` signal with the unread count (badge of the launcher). Without
  a session bus it does nothing and logs once. Tests use `RecordingSink`; `--demo` records
  instead of showing and lists the notifications on the settings page (`recordedJson`).
  Everything is local, no network request is made.
- **Tray.** The core serves the tray itself (`core/sni.rs`, Linux): a `StatusNotifierItem`
  (`org.kde.StatusNotifierItem` at `/StatusNotifierItem`) and its menu as `com.canonical.dbusmenu`
  (at `/MenuBar`), over the connection that already carries the notifications (zbus through
  `ashpd`; no new crate, no Qt Widgets, no QML). The first version used `Qt.labs.platform`
  (`SystemTrayIcon` with a `Platform.Menu`); its menu needs a platform menu from the theme or
  a `QApplication`, which this program (a `QGuiApplication`) does not have, so no icon was
  ever registered (`No native Menu implementation available. Qt Labs Platform requires Qt
  Widgets`). `ksni` was rejected for its own `zbus` 5 and the Unlicense; a hand-written item
  on the `zbus` we have is about 400 lines and gives something Qt cannot: the program *knows*
  whether an icon is shown. The item registers with `org.kde.StatusNotifierWatcher` by object
  path (the watcher takes the sender's unique name), so it needs no bus name of its own, which
  matters in a sandbox. `core/tray.rs` is the pure part: `TrayState` (unread number, pause on,
  translated labels), the menu (`menu`, `event_of`), the `TrayHost` trait (`update`,
  `on_event`) with `NoTray` and a recording fake for tests.
  - Icon: the application icon by name; with unread messages `IconPixmap` is a generated 64 by
    64 badge with the number (`99+` above 99, `core/trayicon.rs`, sent as ARGB pixels, no file).
    The tooltip says how many are unread.
  - Menu: Open, Pause notifications (30 minutes, 1 hour, until tomorrow, resume while paused),
    a line, Quit. A click on the icon shows the window (`showRequest`); Quit asks the window to
    quit (`quitRequest`, `Main.qml` calls `Qt.quit()`).
  - Availability: `trayAvailable` is true only while a watcher exists *and* reports a host
    (`IsStatusNotifierHostRegistered`). The item registers again when the watcher appears (the
    panel restarts) and the program learns when it goes. With no session bus, no watcher or no
    host the program logs once (`no tray icon (...)`) and goes on; nothing waits for the tray.
  - "Closing the window keeps Whinchat in the tray" (`closeToTray`, default off) is only in
    force while `keepInTray` is true: chosen *and* `trayAvailable`. Otherwise the window closes
    and the program quits as usual. When `keepInTray` turns false while the window is hidden
    (the panel died, or the choice was switched off) `Main.qml` shows the window again, so a
    hidden window never outlives its icon.
  - Tests: `core/sni/tests.rs` runs the item against a private `dbus-daemon` (scratch directory,
    own socket, not the session) with a fake watcher: registration, host flag, late and
    vanishing watcher, pixels, tooltip, menu layout and clicks, no bus. Without a `dbus-daemon`
    program they stop early. `core/tests/notify.rs` covers the hub side (`keepInTray`).
- **Window title** is `(N) Whinchat` while `Notifications.unread` is above 0.

`Notifications` singleton:

| Name | Type | Meaning |
|---|---|---|
| `prefsJson` | string | the saved `notifications` object (above) |
| `pausedUntilMs` | double | end of the manual pause (ms since the epoch), 0 for none |
| `closeToTray` | bool | the tray choice |
| `unread` | int | unread of all accounts (same as `App.allUnread`) |
| `showRequest` | int | grows when the window is to be shown (click on a notification, tray Open); `Main.qml` shows, raises and activates the window |
| `recordedJson` | string | `[{"title","body"}]` of what a recording sink got (`--demo`); `""` for the real sink |
| `quitRequest` | int | grows when the tray menu chose Quit; `Main.qml` quits |
| `trayAvailable` | bool | a tray host shows the icon; the settings page notes when there is none |
| `keepInTray` | bool | `closeToTray` and `trayAvailable`: only then closing the window hides it instead of quitting |

| Call | Effect |
|---|---|
| `init()` | call once from `Main.qml` after `App.init()` |
| `setEnabled(areaId, on)`, `setHideContent(areaId, on)` | `areaId` `""` is "All" |
| `setSchedule(areaId, rulesJson)` | replaces the rules of the area; broken rules are dropped |
| `resetArea(areaId)` | the area follows "All" again |
| `setCloseToTray(on)` | saved |
| `pause(how)` | see above; an unknown `how` is ignored |
| `windowActive(on)` | `Main.qml` reports whether the window is shown and active |
| `openConversation(accountId, convId)`, `showWindow()` | what a click on a notification or the tray does (select, then `showRequest`) |

## Contacts, focus profiles and alarm mode

Behaviour and privacy: `docs/contacts-focus.md`.

`Contacts` (singleton; the list follows the core only while `activate(true)` was called, the
dialog does that):

- `json`: `{"status": "stored"|"memory"|"unreadable", "dismissed": n, "entries": [...],
  "suggestions": [{"a": entryId, "b": entryId, "why": "same-name"|"same-detail"|"similar-id"|"similar-name"}]}`.
  An entry: `{id, name, notes, avatar, saved, merged, idents: [{account, person, name,
  accountLabel, accountColor, accountAbbr, detail, live, convs: [{id, title}]}]}`. `avatar` is one of
  `""` (automatic), `blue`, `green`, `orange`, `pink`, `purple`, `teal`, `red`, `gray` (text
  `contacts-color-<name>`). An entry that is not `saved` is an identity nobody touched; its id
  changes when it is kept or merged.
- Invokables: `init()`, `activate(on)`, `merge(a, b)`, `unmerge(id, part)` (index in `idents`),
  `splitAll(id)`, `keep(id)`, `rename(id, name)`, `setNotes(id, text)`, `setAvatar(id, name)`,
  `dismiss(a, b)`, `clearDismissed()`, `find(query)` (JSON array of entries) and
  `card(accountId, name, senderId)` (JSON of the contact of a writer, `""` for none).

`Focus` (singleton): properties `profilesJson` (array of `{id, name, presence, accounts,
muteAccounts, muteAreas, muteConversations, policy: "all"|"alarm"|"none", autoEndMinutes,
schedule: [{days, start, end}]}`; `presence` is `""` for "do not change", else one of
`available busy dnd away brb offline`), `activeJson` (`null`, or `{id, name, presence, policy,
startedMs, endMs, bySchedule, ending, results: [{account, state}]}` with `state` one of `waiting`,
`published`, `failed`, `skipped-capability`, `skipped-blocked`, `skipped-privacy`; text
`focus-result-<state>`), `alarmJson` (`{enabled, sound, contacts: [entryId], senders: [{account,
person, name}], keywords: [{text, wholeWord}]}`), `activeId`, `activeName`, `endMs`. Invokables:
`init()`, `start(id, minutes)` (0 = the profile's own end), `end()`, `saveProfile(json)` (an empty
or unknown `id` makes a new profile), `deleteProfile(id)`, `setAlarmEnabled(on)`,
`setAlarmSound(on)`, `setAlarmContact(id, on)`, `setAlarmSender(accountId, person, name, on)`,
`addKeyword(text, wholeWord)`, `removeKeyword(index)`, `testAlarm()`.

Status for several accounts: `share(presence, accountsJson, until)` sets `presence` (one of
`available busy dnd away brb offline`) on the accounts of `accountsJson` (a JSON array of
account ids, not empty) until `until` (`30m`, `1h`, `2h`, `4h`, `tomorrow` = 08:00 local time),
then puts back what was there. It runs like a profile without a name: `activeId` is `:shared`,
`activeName` is `""`, `activeJson` has `shared: true` (`false` for a profile) and `policy`
`all`; `end()` ends it; it mutes nothing. Nothing happens when no chosen account can show a
status. `peersJson` is `[{account, name, state}]` for every account, `state` `ok` or
`skipped-capability|blocked|privacy` (text `focus-result-<state>`); the dialog greys out the
others. Texts: `shared-status-*`.

The tray menu has a "Focus" submenu (the profiles, and "End focus" while one runs) when at least
one profile exists. Neither `Contacts` nor `Focus` is in the settings export or import.

## Chat windows

Behaviour: `docs/windows.md`. `Windows` (singleton): `stateJson`
(`{"max": 8, "restore": bool, "windows": [...], "raise": {"id", "n"}, "focused": id}`; an entry of
`windows` has the fields of `App.second` (`key`, `accountId`, `convId`, `title`, `accountName`,
`accountColor`, `accountAbbr`, `accountState`, `level`, `capLinkPreviews`, `processState`,
`processText`, `hasOlder`, `loadingOlder`) plus `id` (positive, never reused during a run) and
`geometry` (`{x, y, w, h}` or `null`); `raise.n` grows each time a window is asked to come to the
front), `idsJson` (the ids as a JSON array; it changes only when a window comes or goes), `focused`
(the window worked in, 0 for none). Invokables: `init()`, `open(accountId, convId)` (opens, or
raises the window of that chat; refused for an unknown or blocked conversation and past `max`),
`close(id)` (the person closed it), `setWindowFocus(id, on)` (the window is active and shown; this is
what marks its chat as read), `setGeometry(id, x, y, w, h)` (device independent pixels, checked and
saved), `beginQuit()` (windows that close from now on stay in the list of what to restore).
`App.setUi("restoreWindows", "true"|"false")` is the setting (`Windows.stateJson.restore`). A
conversation that has a window is not selectable in the panes: `selectConversation` and
`selectSecond` raise the window instead. The command palette command `window.open` arrives as the
UI action `window` (open the conversation in focus in a window). Texts: the `window-*`,
`shortcut-window-*` families of `gui.ftl`.

## Update check

Off by default. When the person switches it on (`setCheckUpdates`), the core
asks the GitHub releases API of the project (`api.github.com`, repository
`UPDATE_REPO` in `core/update.rs`) at most once in 24 hours: one HTTPS GET with
the User-Agent `whinchat-update-check`, no identifier, no program version. The
time of the last request is kept in `update-state.json` (a failed request
counts too), so a restart does not ask again. The answer is only compared
(semantic versions; a pre-release is below its release; pre-releases are
offered only to a pre-release); `updateVersion` and `updateUrl` then show a
notice, and the link opens on click. Nothing is downloaded or installed. A
failure is quiet; 404 (a private repository, or no releases) means "no
update". Every request is a line in the traffic log (host `api.github.com`,
feature `updates`, category `metadata`, account `""`), and the flow is the
optional third-party flow `updates` of the application's own data sheet
(`loadDataSheet("app")`; its switch is the opt-in). The repository slug is a
constant (`whinchat-eu/whinchat`, the public repository). Tests use a mock
`ReleaseProvider`; the real one is only built by a normal (not demo) start.

## `securityDetails` JSON

```json
{
  "accountId": "corp:acct-1a2b", "convId": "",
  "level": "encrypted",
  "known": true,
  "transport": {"secure": true, "tlsVersion": "TLS 1.3", "keyExchange": "X25519MLKEM768",
                "postQuantum": true, "host": "chat.example.invalid"},
  "e2e": {"enabled": false, "method": null, "postQuantum": false,
          "verification": "notApplicable"},
  "policy": {"allowUnprotected": false, "requireQuantumSafe": false},
  "network": {"ownAuthorities": 0, "proxy": "off"}
}
```

`network.proxy` is `off`, `environment`, `manual` or `blocked`. QML shows a
"Network settings" block only when there are own authorities or a proxy.

`known` is false when the backend reported nothing; then `level` is `unknown`
and `transport`/`e2e` are `null`. `tlsVersion`, `keyExchange`, `method` may be
`null`. `verification`: `notApplicable`, `unverified`, `verified`. Show only
what is in there; never fill gaps.

## Calendar

The singleton `Pgp` (`bridge/pgp.rs`, beside `App`) mirrors `Core::pgp_view_json` (property
`viewJson`: `enabled`, `locked`, `status`, `config`, `contacts`, `own`, `pending` key changes,
`notice`, `prompt`, and `convs`, the settings of the shown conversations; `status` is `stored`,
`memory`, `unreadable`, `rolled-back` or `missing`, the last with the invokable `startEmptyList()`)
and hands the person's actions to `core::pgp::Pgp`. Its data are described in `docs/pgp.md`. The key change dialog and the
passphrase dialog are in `PgpKeyChangeDialog.qml` and `PgpSecretDialog.qml`; no secret is kept in QML.
The key manager (`KeysView.qml`, with `KeyTrustCard.qml`, `KeyFormDialog.qml` and `KeyVerifyDialog.qml`,
opened by `window.openKeys()` and `--view keys`) adds these invokables to `Pgp`: `setTrustLevel(fp,
level)` (`unknown`, `seen`, `verified`, `blocked`; the contact JSON has `trust` and `source`
`file|wkd|keyserver|received|manual`), `publicKeyText`, `exportPublicFile`, `generateKey`, `renewKey`,
`revokeKey`, `applyRevocation`, `applyRevocationFile`, `backupKey(fp, path, filePassphrase,
keyPassphrase)` (the key's own passphrase locks the copy in the file the way GnuPG reads it),
`restoreKey(path, passphrase, costAgreed)`, `backupCost(path)` (0, the MiB to allow, or -1 refused),
`qrJson`, `checkPayload`,
`checkPayloadFile` and `seedDemo` (demo runs only). Their outcome is the `notice` of the view; a checked
payload carries the `fingerprint` it named. See `docs/keys-and-trust.md`.

The singleton `Mls` (`bridge/mls.rs`) mirrors `Core::mls_view_json` (property `viewJson`: `enabled`,
`rule` `free|forbidden|required`, `status` `stored|memory|unreadable` (an older copy put back is
`unreadable` too), and `convs`, per
shown conversation key `{key, eligible, on, phase, verified, level, keyChanged, hasOffer, required,
safetyNumber, codeText}`, `own` (this installation's key fingerprint or null) and `identities`, a list
`{key, title, fingerprint, level, keyChanged, phase, history: [{fingerprint, atMs, level}]}` for the key
manager; `level` is `unknown|seen|verified|blocked`; `phase` is `idle|inviting|invited|active|out-of-step|restored|peer-restarted|ended-by-peer`)
and has `switchOn(on)`, `act(account, conversation, action)` (`start`, `rebuild`, `accept`, `decline`,
`end`), `setLevel(key, level)` (blocking ends the session and sends the end), `checkCode(key, text)` (`match|mismatch|invalid`), `qrJson(key)` and
`forgetUnreadable()` (the bar and the settings page offer it). A message row of a session carries `pgpJson` `{mls: text|note|warn|hint}`, and a plain
text that came while the session was active or broken `{mls: plain}` ("not end-to-end encrypted");
`PgpBadge.qml` shows it. The bar is `MlsBar.qml` above the composer; `MlsIdentities.qml` is the MLS section of
`KeysView.qml`. See `docs/mls.md`.

The singleton `Calendar` (beside `App`) mirrors `Core::calendar_view`. It is read
only except for the mirroring switches and the confirmed writing of appointments
(below). All of it is off by default; the switches are never in the settings
export and are ignored on import.

Properties: `available` (any account has the calendar feature or is a corp
account), `loading`, `agendaJson`, `pairsJson`, `editJson`.

Invokables: `init()` (call once), `setRange(startMs, endMs)` (window of the view,
at most 62 days; the core fetches 7 days more on each side), `refresh(force)`,
`setBusyBlock(source, target, on)`, `setRealtime(source, target, on, confirmed)`
(`on` without `confirmed` is refused: nothing changes and `pairsJson` is re-sent unchanged),
`dryRun(source, target)` (plans, writes nothing, the result is in the pair's
`status`), `mirrorNow(source, target)`, and for writing `setEditAllowed(account,
on)`, `proposeEdit(op, account, event, draftJson)`, `confirmEdit(token)`,
`cancelEdit()`, `dismissEditResult()`.

Writing appointments has two steps, and the second needs the first. `proposeEdit`
(`op` is `create`, `update` or `delete`; `event` is the `id` of an event of
`agendaJson`, empty to create; `draftJson` is `{title, location, startMs, endMs,
allDay}`, an all-day appointment runs from the UTC midnight of its first day to the
UTC midnight after its last) checks everything and only makes a proposal. The view
shows it in a question that names the account, the calendar, the title and the
time; `confirmEdit` with the token of that proposal is the only way to a write. The
token is random, works once, expires after ten minutes, and a new proposal replaces
the old one. The check is made again at the confirmation. Nothing else writes an
appointment of the person: not a refresh, not the busy blocker.

`agendaJson`: `{startMs, endMs, loading, accounts:[{key, label, abbr, color,
status, scope, error}], events:[{id, account, abbr, color, title, startMs, endMs,
allDay, status, location, mirrored, conflict, conflictWith}], conflicts:[{startMs,
endMs, accounts, count}]}`. Account `status` is one of `ok`, `loading`, `off`,
`denied` (then `scope` names the missing permission, for example
`Calendars.Read`), `failed` (`error` is an error kind) or `blocked`. `title` is
empty when the service hides it. `conflict` is an index into `conflicts` or -1;
an overlap counts only between different accounts. `mirrored` marks Busy
blockers made by Whinchat. All-day events carry their UTC date.

`pairsJson`: `[{source, target, targetLabel, targetAbbr, targetColor, busyBlock,
realtime, canWrite, writeScope, off, status}]`. `status` is `null` or `{state,
dry, create, update, delete, unchanged, stop, failed, atMs}` and never holds
titles.

`editJson`: `{accounts:{<key>:{allowed, canWrite, scope, editable}}, pending, result}`.
`allowed` is the per-account setting "allow changing appointments" (default off,
never exported); `editable` is `allowed` and the backend can write and the account is
connected (`scope` names the permission a corporate account lacks). `pending` is
`null` or `{token, op, account, accountLabel, abbr, color, calendar, event:{title,
location, startMs, endMs, allDay}, before}` (`before` is the appointment as it is now
for a change). `result` is `null` or `{state, op, accountLabel, title, reason, scope,
atMs}` with `state` one of `done`, `conflict` (the appointment was changed elsewhere
meanwhile: nothing was overwritten and the view reads the calendar again), `denied`,
`failed` (`reason` is an error kind) or `refused` (`reason` is the name of a
refusal: `off`, `no-write`, `unavailable`, `no-calendar`, `unknown`, `mirrored`,
`series`, `hidden`, `no-version`, `title`, `place`, `too-long`, `time`, `token`; text
`calendar-refused-<reason>`). Busy blocks made by Whinchat, one appointment of a
series, appointments whose title the service hides and appointments without a version
tag are never changed from here.

Texts: `calendar-*`, `calsync-*` and `shortcut-calendar*` in `gui.ftl`; the
existing `calendar-mirror-notice` and `calendar-sync-warning` explain the
switches. Features `calendar` and `calendar-sync` appear in the account data
sheet as optional flows.

## Scheduled messages and rules

The singletons `Scheduler` and `Rules` (`bridge/sched.rs`) mirror `Core::sched_view` and
`Core::rules_view`; they hold no state of their own. The behaviour is in
`docs/scheduling-rules.md`.

`Scheduler` properties: `itemsJson` (`[{"id","account","accountLabel","accountColor",
"conversation","title","text","dueMs","createdMs","phase","reason","progress","parts","replyTo",
"files":[{"name","size"}],"editable"}]`; `phase` is `waiting`, `due`, `sending`, `missed`,
`uncertain`, `failed` or `cannot`; `reason` is a key of `sched-reason-*`), `missedJson` (the
items that wait for a decision: `missed` and `uncertain`), `byConvJson` (`{"<account>|<conv>":
{"count","nextMs"}}`, the marker in the composer), `status` (`stored`, `memory`, `unreadable`,
`rolledback`) and `resultJson` (`{"token","ok","id"}` or `{"token","ok":false,"error"}` with
`error` a text key `sched-error-*`; the answer to the last `add`, cleared with `clearResult`).

| Call | Effect |
|---|---|
| `add(token, accountId, convId, text, pickedJson, replyTo, filesJson, dueMs)` | keeps a message; `filesJson` is an array of paths or `file://` addresses, copied into the sealed store; the answer is `resultJson` with the same `token` |
| `setTime(id, dueMs)`, `setText(id, text)` | only while nothing of the item went out |
| `sendNow(id)`, `cancel(id)` | send at once; delete the item and its files |
| `resolve(id, "send"\|"reschedule"\|"discard", dueMs)` | the answer to a missed or unclear item; the only way to send an `uncertain` one |
| `presets()` | `[{"id","ms"}]` in the local zone: `in-30m`, `in-1h`, `in-3h`, `evening`, `tomorrow`, `monday` |
| `resolveLocal(year, month, day, hour, minute)` | `{"ok","ms","shifted","ambiguous"}`: the moment of a local time (the interface never does zone arithmetic) |

`Rules` properties: `rulesJson` (`[{"id","name","enabled","match":"all"|"any","conditions":
[{"field","op","values"}],"actions":[{"type"[,"area"]}],"stop"}]`), `statusJson` (`{"op","ok",
"count","warnings"}` or `{"op","ok":false,"error","rule"}`), `testJson` (`{"ok","checked",
"matches":[{"account","sender","title","text"}]}`), `routeCount` and `rejected`. Calls: `save(ruleJson)`
(a rule without `id` gets one), `remove(id)`, `moveRule(id, up)`, `setEnabled(id, on)`,
`test(ruleJson)`, `exportTo(path)`, `importFrom(path, replace)`, `clearRoutes()`,
`clearStatus()`.

Texts: the `sched-*`, `rules-*` and `notify-sched-*` families of `gui.ftl`, plus
`settings-page-rules`.

## Local AI: translation and summary (EXPERIMENTAL)

The singleton `Ai` (beside `App`) mirrors `Core::ai_view`. Everything is off by default and the
policy can forbid it (`allowed` false: every command except the forgetting ones is ignored).
`docs/ai.md` has the rules. Properties: `allowed`, `stateJson`, `translationsJson`, `summaryJson`.

- `stateJson`: `{allowed, installable, languages[], translation: {enabled, target ("" = interface
  language), engine ("ready" | "missing-engine" | "missing-worker"), usageBytes, auto[] (keys
  `account|conversation`), models[{id, from, to, version, licence, host, size, files[{name,
  sha256, size}], installed, bytes, progress ({done, total} or null), error ("" or a reason)}]},
  summary: {enabled, url, allowLan, model, tokenSet, endpointError ("" | "syntax" | "not-local"),
  maxMessages, maxChars}}`.
- `translationsJson`: an object from key `account` U+001F `conversation` U+001F `message` to
  `{state: "pending"}`, `{state: "done", text, from, to}`, `{state: "error", error}` or
  `{state: "needs-source", sources[]}`. In memory only; plain text.
- `summaryJson`: `{stage: "idle" | "ready" | "running" | "done" | "error", prepared: {url, host,
  messages, chars, truncated, mode} or null, text, error}`. `ready` is the state in which the
  dialog shows what would be sent; nothing has been sent yet.
- Invokables: `init()`, `refresh()`, `setTranslationEnabled(on)`, `setTarget(code)`,
  `setAuto(account, conversation, on)`, `translate(account, conversation, message, source,
  automatic)` (`source` may be empty; the core reads the text of the open conversation itself,
  and an `automatic` request needs the toggle of that conversation), `clearTranslation(key)`,
  `downloadModel(id)` (the interface must have shown the confirmation dialog first),
  `cancelDownload(id)`, `deleteModel(id)`, `setSummaryEnabled(on)`, `setSummaryServer(url,
  allowLan, model)`, `setSummaryToken(token)`, `clearSummaryToken()`, `prepareSummary(account,
  conversation, mode ("last" | "since"), count, sinceMs)`, `runSummary()`, `cancelSummary()`,
  `closeSummary()` (forgets the result).
- Texts: `ai-*` (the `ai-lang-<code>`, `ai-error-<reason>`, `ai-model-error-<reason>`,
  `ai-summary-error-<reason>` families), `settings-page-translation`, `settings-page-summary`,
  `feature-translation-models-download`, `feature-summary-local-server`.

## Messages: replies, editing, reactions, files, emoji and drafts

The singleton `Messaging` (`bridge/messaging.rs`) carries everything beyond plain
text. Like `App` it holds no state of its own: it mirrors `Core::messaging_view` and
sends the person's actions as `MessageCommand`s. Every function is hidden when the
backend lacks it; none is disabled with an explanation.

| Property | Meaning |
|---|---|
| `capsJson` | `{accountId: {"replies","mentions","peopleSearch","edit","delete","reactions","attachments","voiceMessages","verification","maxAttachmentBytes","reactionSet","threads","pins","polls","richText"}}`; `richText` is `{"bold","italic","underline","strike","code","codeBlock","quote","lists","links","color","headings"}` (bools), what the service shows of formatting; `reactionSet` is the fixed list of reactions (Teams: six) or `null` (any emoji; a service that refuses one gives `error-reaction-rejected`). Read again when the account connects, because Talk learns its capabilities from the server |
| `transfersJson` | `[{"id","direction":"up\|down","accountId","convId","messageId","attachmentId","name","total","done","state":"running\|done\|failed\|cancelled","error","path"}]`; `error` is a translated sentence, `path` where a download was saved; the newest 40 finished ones stay until dismissed |
| `thumbsRevision` | grows whenever a preview arrived |
| `peopleJson`, `peopleQuery` | `[{"id","name","detail"}]` for the query it answers (a slower, older answer never replaces a newer one); show the list only while `peopleQuery` equals the word typed |
| `draftsStatus` | `stored` (encrypted file), `memory` (no key store: drafts never touch the disk) or `unreadable` (the file did not open; the next save replaces it) or `rolledback` (an older copy of the file was found and not applied; the next save replaces it) |
| `draftKeysJson` | `{"account\|conv": true}`: the conversations that have a draft, never the text; `{}` while the panic lock is on. Changes when a draft comes or goes, not with every key press |

| Call | Effect |
|---|---|
| `sendMessage(accountId, convId, text, replyTo, pickedJson)` | `replyTo` is a message id or `""`; `pickedJson` is `[{"label":"@Name","id"}]`. The core finds each label in the text (word boundary, each place once, at most 100) and makes the character ranges when the message goes out, so the composer never tracks positions. A quote or mention the backend cannot carry is left out, the text still goes. The row appears at once as pending |
| `editMessage(accountId, convId, messageId, text, pickedJson)` | only an own, confirmed message and only with `edit`; otherwise ignored |
| `deleteMessage(accountId, convId, messageId)` | only an own, confirmed message and only with `delete`. QML asks first. The row leaves the list when the backend confirmed |
| `react(accountId, convId, messageId, emoji, add)` | gives or takes back the own reaction; the counters change when the backend confirmed (and again with the event) |
| `searchPeople(accountId, query)`, `clearPeople()` | mention completion (at most 8, empty query clears) |
| `sendFile(accountId, convId, path)` | `path` is a path or a `file://` address from `FileDialog`. Refused before anything is read when the size is above `maxAttachmentBytes` (`attach-error-too-big`). Up to 1 MiB the bytes go inline; a bigger file is copied into the account's staging folder first (see below) and the copy is removed afterwards |
| `downloadAttachment(accountId, convId, messageId, attachmentId, target)` | **only on this call, never by itself.** `target` is a folder (`FolderDialog`: the file keeps its cleaned name and replaces nothing) or a file path (the person chose it in a save dialog). The bytes go to a `.part` file that is renamed when all arrived with the right size; a cancel or an error leaves nothing |
| `requestThumbnail(...)`, `thumbnailKey(...)`, `thumbnailUrl(key, thumbsRevision)` | the preview of a picture; see below |
| `cancelTransfer(id)`, `dismissTransfer(id)` | |
| `saveDraft(accountId, convId, text, pickedJson, replyTo)`, `draftOf(accountId, convId)`, `textForEdit(...)`, `flushDrafts()` | drafts and the text of an own message to edit (`{"text","picked"}`, `""` when it is not editable) |

**Markdown.** The core reads a small Markdown (bold, italic, underline `<u>`, strike-through,
inline code, code blocks, quotes, lists, headings, palette colours `{color:name}`, links, bare
addresses; `docs/formatting.md`) from the text of every message, own and foreign, and makes
`html` from the node tree: text is always escaped, and only
`b i u s tt pre blockquote br a span` exist (`span` only with a palette colour or a heading
size), `a` with a single `href` that is an
`http`/`https` address (no user info, no blanks, no control or direction marks).
Raw HTML in a message is shown as text. QML shows `html` in a read-only `TextEdit`
(`RichText`), colours the links with `Util.linkColored` (the item has no link colour)
and opens a link **only after a confirmation dialog that shows the real address**
(`onLinkActivated`, or "Open link" in the message menu, which is also the keyboard
way). `plain` is for `Accessible.name` and "Copy text". Parser limits: 8000
characters, nesting 6, addresses 2000 characters; fuzz target `markdown_render`.
The composer reads the Markdown as typed and sends each service what it shows
(`Messaging.formatPreview(accountId, text)` answers `{"html","plain","lost":[{"kind","count"}],"formatted"}`:
the message as that service will get it and the kinds it cannot show, which the composer lists in a
note before sending); Ctrl+B, Ctrl+I, Ctrl+U, Ctrl+E, Ctrl+Shift+X and Ctrl+Shift+C mark the selection,
and the formatting bar (`FormatBar.qml`) does the same with buttons for the kinds `richText` allows.

**Previews and the decoder.** A picture preview is the only image the program shows
from an attachment. The core fetches `fetch_thumbnail` (at most 8 MiB, at most three
at a time), hands the bytes to the decoder process (`whinchat-decoder`, sandboxed,
the same one that decodes other pictures) and gets a PNG of at most 320 px back; the
GUI process never decodes the original. `thumbnailUrl` returns a `data:image/png`
address (`""` while it is not there or when it failed; a failed one is not asked for
again in the run). Without the decoder program next to the executable there are no
previews. At most 48 previews or 12 MiB are held; sign-out forgets them. Asking for a
preview is the only automatic transfer; the file itself is never fetched unasked.

**Staging.** A file above 1 MiB goes to the backend by path, so it has to lie where
the backend may read it. `CoreConfig::staging` maps (backend, profile) to the folder
(`whinchat_protocol::paths::staging_path`: the same functions the backends use for their
`staging_dir`, so the interface links no backend crate). A backend in its own sandboxed
process reads it only when that folder is inside its allowed paths; otherwise the
backend answers `PermissionDenied` and the person sees `attach-error-off`. Without a
resolver (the demo, tests) big files fail with `attach-error-no-staging`, small ones
still go inline.

**Drafts.** One per conversation (`account|conversation`), at most 200 of at most
64 KiB. They are kept with the same cipher (XChaCha20-Poly1305) and key store as the
message cache (`docs/cache.md`) in `<data>/drafts.bin`, mode 0600, under a key of its
own (keyring entry `cache:drafts-v1`); the associated data binds the file's purpose.
Never plaintext on disk. Written at most every 2 seconds and at shutdown; sign-out
removes the drafts of the account and "Delete all local data" the file. The composer
saves 0.6 s after typing and when the conversation changes, loads the draft of the
conversation it shows, and clears it when the message goes out. At the end of the program
(`Qt.application.aboutToQuit`) a save that is still waiting goes to the core at once, before
its last write; so it does when a composer goes away (a chat window closes). The
conversation list shows a pencil on rows with a draft (`draftKeysJson`), except on the open
conversation, whose draft is in the composer. The panic lock empties every
composer, also the one of a hidden chat window (text, quote, picked people, an edit under way),
without saving, and so does the answer field of the thread panel (`threadInput`), which keeps
no draft. The core deletes the drafts at every lock, the file and the key in the keyring, as
"Delete all local data" does; there is no flag for it. The unlock asks the core for the draft
again and finds none.

**Emoji.** `qml/Emoji.js` is a built-in list (8 categories, about 430 emoji, search
words in English and German); nothing is fetched. `EmojiPicker` takes `allowed` (the
`reactionSet`): then only those show, without search. The code points are Unicode
characters, the search words are our own (`THIRD-PARTY-LICENSES.md`).

**Keyboard.** The list has a message cursor: Ctrl+Up and Ctrl+Down choose a message,
Enter or the menu key opens its menu (reply, edit, react, copy, download each file,
open each link, delete), R replies, E edits, Delete deletes, Esc leaves. The mouse
way is the right button, a long press, or the "..." button beside the bubble. The
chips, the download button and the "..." button are not Tab stops (a message list
would have hundreds); the menu reaches the same functions. `Accessible.name` of a
message holds sender, time, plain text, "edited", file names and reactions.

The mock for QML tests (`tools/qml-preview/eu/whinchat/app/impl/Messaging.qml`) follows
this section; `capsOverride` changes what an account offers.

## Conversations: "@ me", pins, threads, polls

The singleton `Convo` (`bridge/convo.rs`, `core/hub/convo.rs`) mirrors `Core::convo_view` and sends
`ConvoCommand`s. Everything is gated by `Messaging.capsJson` (`threads`, `pins`, `polls`; the "@ me"
list needs none): hide a control the account cannot use, never disable it with an explanation. The
core checks the capability again for every call. Behaviour and per-backend notes:
`docs/conversations.md`.

| Property | Meaning |
|---|---|
| `revision` | grows whenever something here changed |
| `mentionsCount` | unseen mentions in conversations that are not muted or held back (the badge of the rail's `@` button) |
| `mentionsJson` | `[{"accountId","accountName","accountColor","accountAbbr","convId","title","quiet","unseen","latestMs","items":[{"messageId","sender","snippet","sentAtMs","unseen"}]}]`, newest group first, newest item first; `"[]"` while the view is closed |
| `pinnedJson` | `{"<accountId>\|<convId>": [{"id","sender","preview","sentAtMs"}]}`, oldest pin first, for the conversations shown |
| `threadJson` | `""` while no thread is open, else `{"accountId","convId","rootId","root"|null,"count","replies":[{"id","sender","text","html","sentAtMs","fromMe","pending","failed","edited","deleted"}]}` |

| Call | Effect |
|---|---|
| `mentionsOpen()`, `mentionsClose()` | the "@ me" view is shown or closed (the list is only built while it is open) |
| `mentionsSeen(accountId, convId)` | marks the mentions of a conversation seen; empty `convId`: of the account; both empty: of all |
| `pin(accountId, convId, messageId)`, `unpin(...)`, `pinsLoad(accountId, convId)` | pins, unpins, asks for the pins of a conversation again |
| `threadOpen(accountId, convId, rootId)`, `threadClose()` | the thread panel |
| `sendInThread(accountId, convId, rootId, text, pickedJson)` | an answer in the thread; a backend without threads gets a quote of the root instead |
| `pollCreate(accountId, convId, question, optionsJson, multiple)` | `optionsJson` is a JSON array of texts; the core trims and checks them (two to ten different, non-empty); a bad poll sets the error and sends nothing |
| `pollVote(accountId, convId, messageId, optionsJson)` | `optionsJson` is a JSON array of option ids, the vote as a whole; `[]` withdraws it. The counts change at once |
| `pollClose(accountId, convId, messageId)` | only for an own, open poll |

QML: `MentionsView.qml` (opened by the rail's `@` button, Ctrl+Shift+M and the palette action
`mentions.show`), `PinnedBar.qml`, `MessageConvo.qml` (thread chip), `ThreadPanel.qml`, `PollCard.qml`
(in the bubble) and `PollDialog.qml` (the composer's poll button, `caps.polls`). The mock
(`tools/qml-preview/eu/whinchat/app/impl/Convo.qml`) records the calls in `calls`; a test fills
`mentionList`, `pinsMap` and `threadJson`.

## Quick access

The singleton `Quick` (`bridge/quick.rs`, `core/hub/quick.rs`) mirrors `Core::quick_view` and
sends `QuickCommand`s; the lists live in an encrypted file (`docs/quick-access.md`). Like the
others it holds no state of its own. `init()` is called once by `Main.qml`.

| Property | Meaning |
|---|---|
| `status` | `stored`, `memory` (no key store: nothing touches the disk), `unreadable` (the file did not open; the next change replaces it) or `rolled-back` (an older copy was put back; it is not trusted) |
| `revision` | grows whenever a list changed; bindings that call the lookups below read it |
| `laterJson` | `[{key, accountId, convId, message, title, accountName, accountColor, accountAbbr, dueMs, due, createdMs, gone}]`, due ones first; `gone` when the conversation is not known (any more) |
| `marksJson` | `{"<account>\|<conversation>": "due" or "set"}` for the markers of the conversation list |
| `dueCount` | how many marks are due (the rail badge) |
| `snippetsJson` | `[{id, name, abbr, text}]`, by name; `abbr` is `""` for a snippet without an abbreviation |
| `tagsJson` | the tags of the bookmarks, sorted |
| `bookmarkCount` | number of bookmarks |
| `uiActionJson` | `{n, action, arg}`: the last command that is for the interface (`n` grows); `Main.qml` runs it |
| `resultJson` | `{n, kind, ...}`: the outcome of an import or export, or a refusal (`error`: key `quick-error-*`); `""` for none |

Invokables: `laterSet(accountId, convId, messageId, when, atMs)`, `laterSnooze(accountId, convId,
when, atMs)`, `laterDone(accountId, convId)`, `laterOf(accountId, convId)` (a row of `laterJson`
or `""`); `bookmarkSave(accountId, convId, messageId, note, tag, keepCopy, text, sender, sentMs)`
(the text and sender are kept only with `keepCopy`), `bookmarkUpdate(id, note, tag)`,
`bookmarkDropCopy(id)`, `bookmarkRemove(id)`, `bookmarks(query, tag, accountId)` and
`bookmarkOf(accountId, convId, messageId)` (rows `{id, accountId, convId, message, title,
accountName, accountColor, accountAbbr, note, tag, copy, sender, sentMs, createdMs}`; `copy` and
`sender` are `null` for a bookmark that is a reference only); `snippetSave(id, name, abbr, text)` (empty
`id` adds, empty `abbr` is none; refusals `quick-error-abbr-taken` and `quick-error-snippet-abbr-bad`), `snippetRemove(id)`, `snippetImport(path)`, `snippetExport(path)` (paths come from a
file dialog), `expand(id, accountId, convId)` (the text with the placeholders filled in);
`commands(query, limit)` (`[{id, title}]`, best first) and `runCommand(id)`; `dismissResult()`.
`when` is `10m`, `1h`, `3h`, `evening`, `tomorrow`, `custom` (then `atMs`) or `none`.

The palette is the quick switcher (`QuickSwitcher.qml`): conversations first, then the commands.
Commands for the interface arrive as `uiActionJson` with `action` one of `settings` (arg: page),
`area`, `account`, `later`, `later-add`, `bookmarks`, `bookmark-add`, `snippets`, `search`,
`calendar`, `people`, `shortcuts`, `shared-status` (the dialog of the status for several
accounts).

Texts: the `cmd-*`, `later-*`, `bookmarks-*`, `bookmark-*`, `snippets-*`, `quick-status-*` and
`quick-error-*` families of `gui.ftl`; a command title `X` has its search words under
`X-keywords`.

## Comfort (`Comfort` singleton)

The singleton `Comfort` (`bridge/comfort.rs`, `core/hub/comfort.rs`, `docs/comfort.md`) mirrors
`Core::comfort_view`. `init()` is called once by `Main.qml`.

| Property | Meaning |
|---|---|
| `recentEmojiJson` | `["emoji", ...]`, the newest first, at most 24 |
| `mutesJson` | `[{key, account, conversation, title, accountName, untilMs, service}]`: the mutes on this computer; `untilMs` 0 is "until turned off", `service` is true when the service holds it too |

Invokables: `muteChat(accountId, convId, how)` with `how` one of `1h`, `8h`, `1d`, `1w`,
`forever`, `off`; `clearMutes()`; `markUnread(accountId, convId, unread)`;
`markAllRead(accountId, areaId, spaceId)` (the space of the account when both are given, else the
account, else the area, `""` for all areas; `Main.qml` asks first with `readAllConfirm`);
`emojiUsed(emoji)`.
The capabilities JSON of `Messaging.capsJson` has `muteChats` and `markUnread` (what the
service takes over; the menu says "this computer only" without them). Texts: `conversation-mute*`,
`conversation-mark-*`, `conversation-local-only*`, `mute-*`, `message-quote*`, `emoji-cat-recent`,
`mark-all-read-*`, `area-mark-all-read`, `spaces-mark-read`, `messages-new-divider`,
`messages-jump-new`.

## External content

Link previews of a backend that makes them on its server (`currentCapLinkPreviews`):
when `App.loadExternalOnClick` is true, QML shows a placeholder with a "load" button;
the button calls `unlockExternal` and the `externalUnlocked` role flips. QML shows the
content when `externalUnlocked || !App.loadExternalOnClick` (this equals
`externalContentAllowed`). QML never loads a picture from an address in a message: that
would decode foreign bytes in the interface process, outside the proxy rules, and one click
would load every host of the message. Pictures come from the decoder process (attachments)
and from the click-only link previews (`docs/link-previews.md`).

## Verification of devices and people

For backends with `capVerification` (Matrix): `VerifyDialog.qml` compares emoji with another device
of the same account (opened from `AccountDetail.qml`) or with another person (opened from
`MembersDialog.qml`, or by an incoming request). The core keeps one verification at a time;
`App.verifyJson` is

```json
{"state": "waiting", "account": "matrix:acct-1", "with": "", "emojis": [], "reason": "", "error": ""}
```

`state`: `idle` (nothing runs), `starting` (the request is going out), `waiting` (asked, the other
side has not accepted), `requested` (the other side asked: `acceptVerification`), `ready`
(accepted, the emoji follow), `emojis` (`emojis` is `[{"symbol","description"}]`, seven entries:
compare and answer with `confirmVerification(accountId, true|false)`), `confirmed` (this side
confirmed, waiting for the other), `done`, `cancelled` (`reason` is the backend's short text, English,
may be empty), `failed` (a call failed before the verification existed). `account` is the `accountId`
the state belongs to, `with` the person the flow is with (`""` for another device of the own account);
a dialog shows only the flow of its own account and person. `error` is the translated text of the
last call that failed while the verification went on (for example `confirmVerification` without
network); `""` for none.

- `startVerification(accountId)` calls `Backend::start_verification(own account, own account)`: it
  asks the account's other devices. `startPersonVerification(accountId, personId)` asks another
  person (their Matrix id; the person needs a direct chat with the account, the request travels in
  it). Both are refused (`failed`, `Unsupported`) without the capability. Only one verification
  runs; a second start while one is active is ignored.
- Strictly the person's decision, no automatic step: an incoming request is shown in the dialog and
  announced by a notification (title "Verification request"; with hidden notification content the
  text does not name the person; it ignores the pause and the quiet hours because it is a security
  matter), but it is accepted only by `acceptVerification`, and the emoji are confirmed only by
  `confirmVerification`. `Main.qml` opens the dialog for an incoming request of a person; a request
  of another device of the account is shown in that account's settings. A request that arrives
  while another verification runs is ignored.
- Progress comes from `Event::Verification` only. Events of another flow or account are ignored
  while one runs.
- `cancelVerification` and `closeVerification` (the dialog closed) end a running verification at the
  backend; `closeVerification` also resets the state to `idle`. A finished one is not cancelled.
- Signing the account out drops its verification.

### People of a conversation

`MembersDialog.qml` (the people button in the header of a conversation of an account with
`capVerification`; `Messaging.capsJson` has `verification`) lists the people with the state of their
keys. `App.membersJson`:

```json
{"state": "ready", "account": "matrix:acct-1", "conversation": "!room:example.org",
 "members": [{"id": "@bob:example.org", "name": "Demo Bob", "detail": "@bob:example.org",
              "verification": "unverified"}], "truncated": false, "error": ""}
```

`state`: `idle`, `loading`, `ready`, `failed` (`error` is a translated sentence). `verification`:
`verified` (shield with a check mark), `unverified` (plain shield, with a "Verify" button) or
`notApplicable` (the conversation is not end-to-end encrypted: no shield, no button). The own
account is not listed. `truncated` is `true` when the list was cut to what one answer of the
account process holds (more than 20 000 people or more than 4 MiB): the dialog says that not
everyone is shown. `loadMembers(accountId, convId)` asks (a newer ask wins), `closeMembers()`
resets. The list is read again when a verification of that account ends as `done`.

### Key backup

For backends with `capKeyBackup` (Matrix) the settings of the account have a "Key backup" section
(`AccountDetail.qml`, `KeyBackupDialog.qml`). The backup is opt-in: nothing is backed up until the
person sets it up. `App.keyBackupJson`:

```json
{"state": "disabled", "account": "matrix:acct-1", "working": "", "keyWaiting": false,
 "restored": false, "error": ""}
```

`state`: `idle` (nothing asked), `checking`, `unknown`, `disabled`, `incomplete` (a backup exists but
this device lacks its secrets: restore), `enabled`. `working`: `""`, `checking`, `enabling`,
`restoring`. `error` as above. `refreshKeyBackup(accountId)` reads the state (the settings page does
it when it opens), `enableKeyBackup(accountId)` sets the backup up, `restoreKeyBackup(accountId,
key)` restores with the recovery key the person typed, `closeKeyBackup()` resets.

The recovery key is never part of `keyBackupJson` or of any log. After `enableKeyBackup` the core
holds it only until QML calls `takeRecoveryKey(accountId)`, which returns it once (`""` afterwards, or
when none waits) and forgets it; `keyWaiting` says that one waits. The dialog shows it on screen
with a "Copy the key" button (the key reaches the clipboard only on that click), and the dialog cannot be closed by a stray click or Escape while it shows
the key. Closing the dialog drops a key nobody took. The typed key travels as a `Password` (prints
as nothing) and is erased after the call. A second `enableKeyBackup` on an account that has a
backup is refused by the backend (`Conflict`): it would replace the recovery key.

### Single sign-on

The Matrix form (`SignInPassword.qml`) calls `discoverSso(backendId, server)` when the server
field is done. `App.ssoJson`:

```json
{"state": "ready", "server": "matrix.example.org",
 "providers": [{"id": "oidc-demo", "name": "Demo Login"}]}
```

`state`: `idle`, `checking`, `ready` (the server offers single sign-on and the backend has
`sso_sign_in`), `none`, `failed` (the password form stays in both). The form shows the buttons
only when `state` is `ready` and `server` is the address in the field. A provider-less `ready` is one
button; with providers there is one per provider. `beginSsoSignIn(backendId, server, provider)`
(`provider` `""`: the server chooses) starts it: `signInState` becomes `waiting` with `signInUrl` set
and `signInCode` empty (the page runs in the browser; `SignInView` opens it once by itself and
`SignInCode` shows it as a link). The core listens on the loopback address; `cancelSignIn()` closes the
listener. Nothing of the token is in any property.

### Spaces

For backends with `Capabilities::spaces` (Matrix) the sidebar has a space switcher (`SpaceBar.qml`)
and the dialog `SpaceRoomsDialog.qml`. `App.spacesJson`:

```json
{"available": true, "current": "matrix:acct-1|!top:example.org",
 "spaces": [{"key": "matrix:acct-1|!top:example.org", "account": "matrix:acct-1",
             "accountName": "Demo", "id": "!top:example.org", "name": "Demo Top", "depth": 0,
             "invited": false, "rooms": 2, "unread": 3, "selected": true}],
 "rooms": {"state": "ready", "account": "matrix:acct-1", "space": "!top:example.org",
           "items": [{"id": "!r:example.org", "name": "Demo Room", "topic": null, "space": false,
                      "members": 4, "suggested": false, "joined": false, "joining": false}],
           "error": ""}}
```

`available` is false (and the switcher hidden) when no account with the capability has a space.
`spaces` is ordered with a space followed by the spaces below it (`depth`). `selectSpace(accountId,
spaceId)` filters the conversation list to the rooms of the space and of the spaces below it
(`""`, `""` shows everything; an unknown space or an invitation changes nothing). `rooms.state` is
`closed`, `loading`, `ready` or `failed`; `loadSpaceRooms(accountId, spaceId)` asks the server (a
newer ask wins), `closeSpaceRooms()` resets, `joinSpaceRoom(accountId, roomId)` joins a room (or
accepts an invitation; the room id is the invited space's). `error` is a translated sentence.

## Blocked connections

An unprotected connection is refused by default. The account gets `state`
`blocked` and `errorText`; its `level` is `unprotected`. QML offers "allow
unprotected" behind a warning dialog; on confirm it calls
`setAllowUnprotected(accountId, true)`. There is no setting for certificate
checks and none must be added.

## Policy, network and support bundle

`policyJson`: `{"present", "active", "files": [{"name", "description",
"ignored" (the reason, "" when the file is applied)}], "warnings": [text],
"locked": {"<setting>": {"value", "source" (file name)}}, "rules": [{"id",
"value", "source"}]}`. `present` is false when there is no policy file, `active`
is true when at least one file is applied. A locked setting is shown by the
setting's own switch, disabled, with `PolicyNote` ("Managed by your
organisation"); `Util.policyLock(json, key)` returns the entry or `null`. The
values of locked settings are what the other properties (`requireQuantumSafe`,
`checkUpdates`, ...) report already; QML does not apply them itself.
`cache.retentions` lists the retention choices that the policy allows.

`netJson`: `{"mode": "system"|"direct"|"manual", "url", "user", "noProxy",
"hasPassword", "ca": [{"fp", "label"}], "error" (a `net-error-*` key or ""),
"systemProxy" (scheme and host of the environment's proxy, never credentials),
"paths": [{"id": "plugins"|"previews"|"models"|"keys"|"crashreports"|"updates"|"telegram"|"summary", "via":
"proxy"|"direct"|"refused"|"local"}]}`. `paths` says how each path with its own
connections is routed now (`refused`: a broken proxy setting, or the policy requires
a proxy and none applies; `local`: a server on this computer or network, never a
proxy). Texts: `net-path-<id>`, `net-via-<via>`. Link preview failures have the
reason `proxy` (`preview-error-proxy`), model downloads `ai-model-error-proxy`. The
policy page has two more rule ids, `require-proxy` and `deny-hosts`.

`supportJson`: `{"state": ""|"done"|"failed", "name"}` (`name` is the
file written, without folder).

A command the policy refuses ends in the usual error text (`error-policy-*`
keys of `core.ftl`).

## Calls (`Calls` and `CallDevices` singletons)

User level: `docs/calls.md`; the engine and trust model: `docs/calls-architecture.md`. `Main.qml`
calls `Calls.init()` and `CallDevices.init()` once (a test enforces it). The call buttons and the
call list are shown only where `Messaging.capsJson[account]` has the capability (the core reports every
`call*` flag as `false` while the program has no media engine, `MediaMode::Off`, so a backend that
offers calls gets no button without one): `callAudio`,
`callVideo`, `callScreenShare`, `callGroup` (bools) and `callSecurity` (`"none"`, `"transport"`,
`"e2e"`, the best the backend can negotiate; the window shows what *was* negotiated, not this).

`Calls` (`bridge/calls.rs`, `core/hub/calls.rs`, `core/callsjson.rs`) mirrors `Core::calls_view`:

| Property | Meaning |
|---|---|
| `revision` | Counts every change; pass it to the functions below to make bindings update |
| `callsJson` | `[{account, call, conversation, peer, direction ("incoming"/"outgoing"), kind ("audio"/"video"), state ("ringing"/"calling"/"connecting"/"active"/"reconnecting"/"ended"), security ("none"/"transport"/"e2e"), group, connection ("direct"/"relayed"/"unknown", from `CallRow.route`), hideIp ("Hide my IP address" is in force for this call), muted, videoOn, sharing (pictures flow), sharingAsking (the system's dialog is open, nothing is shared yet), screenNote (a text key `call-screen-refused`/`-cancelled`/`-failed` or `""`), silent, quality ("unknown"/"good"/"fair"/"poor"), rttMs (number or null), startedMs, activeMs, peers [{id, name}]}]`; `silent` is a ring the rules held back |
| `logJson` | `[{account, call, conversation, peer, direction, kind, outcome ("ended"/"missed"), reason, netBlock, startedMs, durationMs, seen}]`, newest first, at most 200; `reason` is one of `hangup declined busy timeout policy privacy network failed-signaling failed-media failed-ice failed-dtls failed-device failed`; `netBlock` is the text key (`call-net-*`) of the network rule that stopped the call, `""` for none, and it is the more exact reason |
| `noticesJson` | `[{account, conversation, kind ("audio"/"video"), peer, what ("ringing"/"in-progress"/"ended"/"missed"), atMs}]`: hints about calls on services where this program cannot take part (`CallEvent::Notice`), newest first, at most 20, one per conversation; information only, nothing to accept or decline; no name or conversation while locked |
| `rulesJson` | `{locked, callsAllowed, videoAllowed, screenShareAllowed, prefs: {ringSound, ringVolume, notify}}` (policy and the person's choices; the devices, the processing and push to talk are `CallDevices`, "Hide my IP address" is `App.callsHideIp`). `ringSound` (the ring tone and the ringback, on by default) and `ringVolume` (0 to 100, default 70) drive the tone the core plays (`devices/ring.rs`) |
| `accountsJson` | `{accountId: {name, color, abbr}}` for the ring and the list |
| `ringing`, `heldBack`, `missedUnseen` | Counts for the rail badge: calls that ring loud, calls the rules held back, missed calls not seen |

Invokables: `start(account, conversation, kind)`, `accept(account, call, kind)` (`kind` `audio`
answers a video call with sound only), `decline`, `hangup`, `silence(account, call)` (Esc in the
ring window: the ring tone stops, the call goes on ringing), `setMute(account, call, on)`,
`setVideo`, `setScreenShare(account, call, on)` (only a request: the banner shows when the core
reports `sharing`), `markSeen(account)` (`""` for all), `setPref(key, value)` (keys as in `prefs`;
the value is a string, anything else is refused), `kindOf(account, conversation, revision)` (`"direct"`, `"group"` or `""`)
and `frameUrl(account, call, tick)` (the newest picture of the other side as a `data:image/bmp`
URL, at most 640 px wide, `""` when none; polled by a timer, no change signal). While the
program is locked the core blanks names and conversations.

`CallDevices` is the device layer (`bridge/devices.rs`, `docs/device-privacy.md`; the full member
list is in the doc comment of that file): `microphonesJson`, `speakersJson`, `camerasJson`
(`[{id, name}]`), the chosen ids `microphoneId`, `speakerId`, `cameraId` (`""` is the system
choice) with `microphoneMissing`, `speakerMissing`, `cameraMissing`, the switches `echoCancel`,
`noiseSuppress`, `autoGain`, `pushToTalk` (set with `enableEchoCancel(on)` and so on),
`pttKey`, `pttKeyCode` (a Qt key code, 0 for none), `level`, `peak`, `microphoneOpen`,
`cameraOpen`, `transmitting`, `error` (a `calldev-error-*` key or `""`); invokables
`setMicrophone`, `setSpeaker`, `setCamera`, `choosePttKey(name)` (a letter, a digit, `Space` or
`F1` to `F12`; `false` for any other), `pttKeyName(code)`, `pttPressed(held)`,
`testStart(microphone, camera)` and `testStop()` (the tests of the settings page),
`previewUrl(revision)`, and for the QR scan dialog (`QrScanDialog.qml`, docs/keys-and-trust.md)
`scanStart()` (opens the camera alone; answers a `calldev-error-*` key or `""`), `scanStop()`,
`scanPoll()` (sends the newest frame to the decoder process, one at a time, and answers
`{scanning, busy, kind, text, error, frames}`: `kind` is `key`, `mls` or `other`, `text` only for
the first two, `error` a `qr-error-*` key) and `scanFile(path)` (a picture file, no camera). A
device opens only for `testStart`, `scanStart` or an answered call; the scan ends on `scanStop`,
when the window is hidden and on lock. The speaker also opens for the ring tone (docs/calls.md).

Texts: `call-*`, `calls-*`, `settings-page-calls`, `shortcut-call-*`. Run-time families:
`call-state-*`, `call-end-*`, `call-quality-*`, `call-security-*`, `call-connection-*`,
`call-notify-*`, `call-net-*`.

## Media: viewer, gallery, voice messages (`Media` singleton)

Details and limits: `docs/media.md`. The `Media` singleton owns no message state; the pictures
and clips come from the core. Texts: `viewer-*`, `gallery-*`, `voice-*` and `record-*` in
`gui.ftl`; the reasons the core gives (`viewer-error-*`, `voice-error-*`) in `core.ftl`.

| Member | Meaning |
| --- | --- |
| `revision` | grows when a picture or clip changed; the last argument of the `...Info` and `...Url` calls, so a binding asks again |
| `fileKey(accountId, convId, messageId, attachmentId)` | the key of a file for the calls below |
| `viewImage(accountId, convId, messageId, attachmentId)` | **only on this call**: fetches the picture and has the decoder process make a PNG of it (never decoded in the interface) |
| `pictureInfo(key, revision)` | `{"state":"none\|loading\|ready\|failed","w","h","reason"}`; `reason` is a translated sentence |
| `pictureUrl(key, revision)` | a `data:image/png;base64,...` address of a ready picture, else `""` |
| `filesJson(accountId, convId)` | the files of the loaded history, newest first: `[{"messageId","attachmentId","name","size","mime","kind","voice","thumb","sender","sentAtMs","fromMe"}]` |
| `loadVoice(accountId, convId, messageId, attachmentId)` | **only on this call**: fetches a voice message and has the decoder process turn it into PCM |
| `voiceInfo(key, revision)` | `{"state":"none\|loading\|ready\|failed","durationMs","peaks":[0..255 x 64],"reason"}` |
| `play(key, fromMs)`, `pause()`, `resume()`, `stop()`, `seek(ms)`, `setPlaybackSpeed(v)`, `poll()` | the player; one clip at a time. `poll()` is called about ten times a second while a clip plays or a recording runs |
| `playingKey`, `playing`, `paused`, `positionMs`, `speed`, `playError` | state of the player; `playError` is a text key (`voice-error-*`) |
| `canRecord(accountId)`, `maxRecordSeconds()` | recording is offered for the account; the longest recording (300) |
| `recordStart(accountId)` | opens the microphone: call it only after a click **and** the consent text |
| `recordSend(accountId, convId)`, `recordCancel()` | closes the microphone and sends (encoded in the decoder process) or drops the recording |
| `recordPause()`, `recordResume()` | closes the microphone and keeps the recording (window minimised or hidden, other conversation, lock); opens it again (only on a click) |
| `recording`, `recordMs`, `recordLevel`, `recordLimit`, `recordError`, `recordPaused` | state of the recorder; `recordLevel` is 0 to 1, `recordLimit` is set when the 5 minutes ran out, `recordError` a text key, `recordPaused` while paused |
| `recordOwner` | `"account|conversation"` the recording is for; written by the interface before `recordStart`, cleared when nothing records |

The mock in `tools/qml-preview/eu/whinchat/app/impl/Media.qml` has the same members plus
`advance(ms)` (lets the player and recorder clock run) and `calls`.

## Texts QML must supply (`locales/{en,de}/gui.ftl`)

The core supplies `error-*` (including `error-insecure-connection`,
`error-account-exists`), `presence-*` and `core-*` keys in `core.ftl`
(`core-area-suggest-work`, `core-area-suggest-private` are default names for
new areas). The core also looks up `conversation-notes` (title of the notes
chat) through `tr`; that key lives in `gui.ftl` and must stay there. Keys QML
must add:

- `level-<unprotected|encrypted|e2e|quantum|unknown>` (short label) and
  `level-<...>-hint` (tooltip/explanation, for `quantum`: end-to-end encrypted
  and post-quantum on both layers).
- `account-state-<connecting|connected|reconnecting|offline|blocked>`.
- `feature-<key>` for every data-sheet feature. Keys known now:
  `messages`, `contacts`, `presence`, `files`, `calendar`, `account`,
  `link-previews`, `crash-reports`, `gifs`, `external-images`, `read-receipts`, `typing`, `updates` (the application's own data sheet).
  A backend may add its own; when `tr` returns the key itself, show the raw
  feature key.
- `category-<account|messages|contacts|presence|files|calendar|metadata>`.
- Labels for: areas (rail "All", add/rename/delete area, area name prompt),
  account settings (label, colour, abbreviation, area, sign out, allow
  unprotected + warning text, read receipts, typing indicator), security details
  dialog (transport, TLS version, key exchange, post-quantum yes/no, host,
  end-to-end on/off, method, verification), data sheet (feature, hosts,
  categories, third party, optional, enabled), traffic log (time, host, feature,
  category, bytes out/in, clear), privacy settings (only quantum-safe
  connections, load external content only on click, notifications without
  content, delete all local data + confirmation), external content placeholder
  and "load" button, add-account dialog (backend, kind, server address).
  The QML sets the names (see `qml/` and `locales/*/gui.ftl`); `tools/check-gui-texts.sh` must skip `core-`.

## `--screenshot` hook

`App.screenshotSpec` holds a JSON object (empty string in normal runs):

```json
{"path": "out.png", "width": 1040, "height": 680, "delay": 1500,
 "open": null, "area": null, "account": null, "view": "", "signIn": null}
```

| Key | Meaning |
|---|---|
| `open` | n-th row of `ConversationsModel` to select first (`--open n`), `null` = none |
| `area` | n-th row of `AreasModel` to select (`--area n`), `null` = stay on All |
| `account` | n-th row of `AccountsModel` the dialog `view` is about (`--account n`), `null` = 0 |
| `view` | `""` (main window), `settings`, `accounts` (the account list), `accountSettings`, `security` (details of the selected conversation, else of the account), `dataSheet`, `trafficLog`, `addAccount`, `backup`, `privacy`, `notifications`, `crashReports`, `quickSwitcher`, `shortcutHelp`, `gallery` (the files of the open conversation), `viewer` (its newest picture), `chatWindow` (the open conversation in a chat window of its own, `docs/windows.md`), `callRinging` (the ring window; with `--demo` a demo call rings one second after the start unless `WHINCHAT_DEMO_CALL` is set), `callActive` (starts a demo video call in the open conversation, `c1` when none is chosen, and shows its window), `callList` (the call list with a few synthetic entries), `callSharing` (as `callActive`, also on `c1`, and the demo's synthetic screen is shared once the call runs: the notice with its stop button); , or `settings:<page>` for any settings page (`settings:pgp`); the hook opens it (`--view name`). More views for demo pictures, each on the conversation it needs when none is chosen with `--open` or `--chat` (Demo Alpha): `formatBar` (`c1`: the composer with the format bar, the draft and the preview; with `--chat 1:c4` it shows what a service with fewer marks does to it), `pollCreate` (`c2`: the dialog with a question and two answers), `pinned` (`c1`: the pin line and the list of pins), `thread` (`c4`: the thread panel), `chatThread` (`c4`: a chat window with its thread panel), `mentions` (the "@ me" list), `searchFilters` (the search with the filters open), `conversationsEnd` (the conversation list scrolled to its end), `conversationSearch` (the title search for the first word of the last loaded title, the services asked), `muteList` (two chats muted, the page Notifications scrolled to the list), `voiceCard` (`c1`: a voice message that plays), `voiceRecord` (`c1`: the recording sheet, with the demo's fake microphone), `voicePaused` (the same, then the window minimised and shown again: the paused bar), `gallery` and `viewer` (`c1`: its files and the newest picture), `conversationMenu` (the menu of the first row of the list), `messageList` (`c1`: reply quote, reactions, picture, files, edited and deleted message, voice message), `messageMenu`, `reply`, `emoji` and `mention` (`c1`: the menu of a message, a reply bar, the emoji picker, the list of people after `@Br`), `calendarAgenda` and `settingsCallsEnd` (the call settings scrolled to the end). `WHINCHAT_DEMO_AUDIO_ONLY=1` makes the demo offer no video and no screen sharing, (as a backend without video does) |
| `chatAccount`, `chatConv` | `--chat <account>:<id>`: select the conversation with this id (the id the backend gives it, in the demo `notes`, `c1` to `c7`) of the n-th account, instead of the n-th row. The accounts of the demo are the three levels: 0 Demo Alpha (end-to-end, post-quantum TLS), 1 Demo Beta (encrypted), 2 Demo Gamma (unprotected). `--area 0` shows the work area, which is Alpha only |
| `draft` | `--draft <text>` (at most 1000 characters): put the text into the composer of the open conversation (never sent); for the view `formatBar` it replaces the demo text |
| `report` | `--ui-report` (only with `--demo`): see "Test of the real window" below |
| `signIn` | `personal`/`work`: start the in-app sign-in of the first backend |
| `split` | n-th row of `ConversationsModel` to open in pane 1 (`--split n`; also switches the split view on for the run), `null` = none |

With `--demo` the option `--process starting|running|restarting|failed|stopped|mixed` makes the demo accounts show a background process in that state (`mixed`: the accounts take turns as running, restarting and failed), for screenshots of the states.

Command line: `--lang en|de|fr`, `--theme <name>` (the values of `theme`), `--accent <#rrggbb>`
override the saved language, theme and accent for one run; they are never saved. So do
`--font-scale <80-200>` (percent, `%` allowed), `--compact` and `--split <n>`.

The hook order is: resize, `selectArea`, `selectConversation` (`--chat`, or the conversation the view
needs), `selectSecond`, open `view`, put the `--draft` text in, then save the picture of the window and
quit. `ScreenshotHook.qml` implements it.

### Test of the real window (`--ui-report`)

`whinchat --demo --ui-report [--chat <n>:<id>] [--view <name>]` runs the real `Main.qml` with the
demo backend like `--screenshot`, but instead of a picture it writes one line on standard error
(Qt needs `QT_FORCE_STDERR_LOGGING=1` to put it there) and quits: `WHINCHAT-UI-REPORT {json}`.
`UiReport.qml` makes it. The JSON has `main` and one entry of `chatWindows` per chat window, each
with `names` (the `objectName`s of the items that are visible, with their count), `popups` (the
popups that are open: `name`, `modal`, `escapes` = closes with Esc), `shortcuts` (the shortcuts of
the window that are enabled) and `modalOpen`; `state` (the open chat, its level, the capabilities
the account offers, `mentionsCount`, the number of pins); and `menus` (the names the message menu and
the menu of the first conversation add; only without `--view`).

`crates/whinchat-gui/tests/real_main.rs` runs it for the three demo levels, polls, threads, pins,
the second window and every dialog, and asserts what must be visible and have state: the attach,
microphone, poll and format buttons, the pin line, the "@ me" badge, the thread entry and the mute
and mark-unread entries of the menus. It fails when `Messaging.init()` or `Convo.init()` is missing
in `Main.qml` (no capabilities, no state) and when a dialog is open that `modalOpen` does not know
(its shortcuts would still run) or that does not close with Esc. The tests skip with a message
when the machine has no Qt `offscreen` platform or a QML module is missing; set
`WHINCHAT_SKIP_UI_TESTS=1` to skip them on purpose. They never use a real profile, microphone,
camera or screen: the demo has synthetic sources only.

## Keyboard, accessibility and display

The shortcuts are fixed and listed in `docs/shortcuts.md` (and in the help dialog,
Ctrl+/ or ?). QML implements them in `Main.qml`; the core only knows `focusPane`.
Rules for QML:

- Every interactive item has `Accessible.name` (or a `text`), a role and, where
  useful, a description. Protection levels always show icon and text, the account
  dot has its label and abbreviation as accessible name and tooltip (and as text
  with `showAbbr`).
- Every control shows a focus ring of at least 3:1 in every theme
  (`tests/tst_contrast.qml`), is at least 32 px high and wide (`Theme.touchMin`),
  can be reached with Tab, and dialogs keep the focus inside and give it back.
- Sizes come from `Theme` (`Theme.px(n)`, `Theme.s1..s6`, `Theme.fontX`), never
  fixed pixel values for text or for boxes that hold text. Compact view: use
  `Theme.rowHeight`, `Theme.listAvatar`, `Theme.messageGap`, `Theme.bubblePad`.
- Animations use `Theme.ms(n)` and stop when `Theme.reducedMotion` is true.

## First start and help

- **The flag.** `firstStartDone` is saved in `gui.json`. A new profile has none: no settings file and no
  account. The core decides at start: a settings file that exists (also a broken one), or any stored
  account, means done (an account without the key writes it). A file written before the assistant
  existed has no key and counts as done. The flag is not part of a settings export or import.
- **The assistant** is `SetupWizard.qml`, opened by `Main.qml` at start when `App.firstStartDone` is
  false, and by `win.openSetupWizard()` (Settings > General, the help). It covers the window and the
  window behind rests (`modalOpen`, no Tab, no mouse). The account step uses the sign-in page of the
  window (`addingAccount`) and the assistant waits until that page is left or a sign-in is done. The
  privacy step shows the switches as they are and sets nothing by itself. `--demo` never shows it unless
  `--view wizard[:language|look|privacy|account|notify|done]` asks.
- **Help.** `HelpDialog.qml`: F1 (rests under a dialog; F1 is refused as the panic key and as the
  push-to-talk key), the `?` button of the left bar, Settings > General. Content: where to start, the
  padlocks of messages (`level-*`) and calls (`call-security-*`) in the words of the padlocks, "What's
  new" (`App.whatsNew()`, English, German and French), links to the manual, the shortcut list and the
  assistant. `--view help`.
- **Manual.** `ManualDialog.qml` (`win.openManual()`, from the help and Settings > General): the user
  manual built into the program (`docs/manual.md`, `crates/whinchat-gui/data/manual.de.md` and
  `manual.fr.md`, compiled in by `core/manual.rs`; no file or network access). `App.manual(query,
  markBg, markFg)` answers a JSON array of sections `{title, head, hits, blocks: [{html, plain, hits}]}`:
  the text as Qt rich text (escaped; only `b`, `tt`, `table`/`tr`/`td` and the hit `span`), every hit of
  a query of two letters or more marked in the two `#rrggbb` colours. The contents (left, or above the
  text below 600 px) list the sections with hits; Enter/Shift+Enter (F3/Shift+F3) walk the hits, Down
  goes to the contents, Up/Down pick a section, Enter or Right goes to the text (PageUp/PageDown,
  Home/End), Left back, Ctrl+F to the search, Esc closes. `--view manual`, `manualSearch` (searches
  "VPN").
- **Demo views of the P11 dialogs.** `importCost` (the passphrase of an import whose key needs
  512 MiB: the cost warning), `accountPrivatePeers` (the first account's settings at "Calls: allow
  peers in the local network"), `keysScan` (the key comparison, then the scan dialog with the
  synthetic camera: the code is read in the decoder process and checked) and `keysScanOpen` (the
  scan dialog with the camera picture kept on screen).

## Plain error messages

`core/errinfo.rs` adds to the reason of an error (`errorText`, the `error-*` text) a title for the
situation, a next step and a technical line, so the many places that set an error stay as they are:

- **Title:** only for `send` (`finish_send`, "Your message was not sent.") and `sign-in`
  (`sign_in_failed`, "The sign-in did not work."); `State::set_error_during(context, kind)`.
- **Next step:** `error-next-*` (core.ftl), chosen from the error key; an error whose reason already says
  what to do (the OpenPGP ones, the Telegram setup ones) has none.
- **Details:** `error=<code>; during=<situation>; version=<x>`, built from fixed words only: no
  address, name, token or message text.
- **Storage:** `error-storage` is set when the settings file or the account store cannot be written
  (a full disk, a folder that is not writable).
- **In QML:** `ProblemNotice.qml` is the one component (reason, next step, a "Details" fold, an optional
  action). `ErrorBar` (`errorText` + `errorInfo`), `ConnectionBanner` (offline and reconnecting) and the
  problem line of `ProcessSection` (a stopped background program) use it.
- **Not migrated** (these keep their own text and have no next step or fold): the reasons of the
  settings import and export (`settings-io-error-*`), the OpenPGP refusals (`pgp-notice-*`,
  `error-pgp-*`), the sign-in step errors of Telegram, the link preview, translation, summary and model
  download errors, the calendar sync and call end reasons, the plugin messages, the file transfer
  reasons (`attach-error-*`), the scheduled-message reasons, and the composer's hint for a stopped
  background program (`process-composer-hint`). Their reasons are plain already; the next step and the
  fold can be added by giving their place a `ProblemNotice`.
- Test: `qml/tests/tst_problem.qml` (component and places), `core/tests/firststart.rs` (the core).

## `--demo`

Starts the app with synthetic backends: 3 accounts, 2 areas, all in memory (no
file is read or written except the optional `--settings` file; no network).

Without `--demo`, `--settings <file>` keeps everything of the run beside that file: its config, data, cache and state directories lie in `xdg/` next to it, so the profiles and sign-ins of a normal run are neither read nor deleted by `deleteAllLocalData`.

| Account | Area | Level | Notes |
|---|---|---|---|
| Demo Alpha (work, abbreviation `DA`) | Work | `quantum` (conversations: some `e2e`) | all capabilities, unread conversations |
| Demo Beta (personal) | Private | `encrypted` | all capabilities |
| Demo Gamma (personal) | Private | `unprotected` (allowed) | no calendar, no calls |

Events of the demo backends include traffic records, so `TrafficModel` fills.

The demo has no background processes (the accounts run inside the app); `--process`
only shows the states.

## Background processes

In a normal run every account runs in its own `whinchat-host` process (`docs/ipc.md`);
the interface process holds no sign-in, token or keyring access. The core follows the
supervisor's state per account and the interface shows it:

- Account list and account settings: `AccountsModel.processState` and friends. A
  process that is not running shows its plain-language `processText` in the row (with
  an icon) instead of the usual line, and the settings page (`ProcessSection.qml`, at
  the top of the page) names the state, the restarts, the sandbox and offers
  "Restart" while `failed` or `stopped`.
- Conversation list: the rows of such an account stay, dimmed and marked (`stale`).
- Composer (`Composer.processState`): disabled with a hint until the process runs; the
  typed text stays in the field and nothing is sent or cleared. A message that was sent
  just before the process died, or while it restarts, is shown as pending and goes out
  when the process runs (up to 30 s); when the process stays down it is marked as
  failed, never dropped.
- When the connection comes back after a loss (a restart of the process, a reconnect)
  the core fetches the conversations and the open histories again: unread counters are
  the backend's again and no message appears twice.
- Texts: the `process-*` keys of `gui.ftl` (and `messages-loading-older`).

## Rules

- Every visible text comes from `tr`/`trArgs` (Fluent). The texts of notifications, the tray and the window title are the `notify-*`, `tray-*` and `window-title-*` families of `gui.ftl`; the French ones are machine translated and marked. No literal UI text in QML.
- Colours, spacing, radii and fonts come from the `Theme` singleton only; its colours
  come from the theme file (`docs/themes.md`), never from literals in components.
  Account colours are data (`#rrggbb` from the model); derive text colour for
  badges from their luminance in `Util`.
- Icons are Phosphor SVGs in `qml/assets/icons/`, tinted by the theme, except `security-*.svg` (the four protection levels): original Whinchat drawings, see `THIRD-PARTY-LICENSES.md`. Shields are reserved for verification.
- Hide what an account cannot do (`cap*`, `Messaging.capsJson`); never disable with an explanation
  unless a design says so.
- The UI never parses ids; it passes them back as received.
- Lists are only read through the models; there are no JSON lists any more
  (only `backendsJson`, `securityDetails`, `screenshotSpec`, `searchJson`, `cacheJson`).
