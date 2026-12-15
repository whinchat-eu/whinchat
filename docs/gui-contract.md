# GUI contract

The Qt Quick front end (`crates/whinchat-gui`) is split in three layers. This
file is the interface between the last two.

1. **Core** (`src/core/`, no Qt): talks to backends through the `Backend` trait
   only, holds the application state, runs on a tokio runtime. Unit-tested.
2. **Bridge** (`src/bridge/`, cxx-qt): one QObject `App` that exposes the state
   to QML and forwards user actions to the core. Updates from async tasks
   reach the UI thread through `CxxQtThread::queue`; the UI thread never
   blocks.
3. **QML** (`qml/`): views, theme, icons. Imports the module
   `eu.whinchat.app` and uses the singleton instance `App` (registered as a
   QML singleton, so QML writes `App.conversations`).

Lists are passed as JSON text (`QString`); QML parses them with `JSON.parse`.
Shortcut: replace by `QAbstractListModel` when list sizes need it.

## Properties of `App` (read-only for QML unless marked rw)

| Name | Type | Meaning |
|---|---|---|
| `signedIn` | bool | at least one account is signed in |
| `accountsJson` | string | `[{"id","backend","name","kind":"work|personal","active":bool,"presence":"..."}]` |
| `conversationsJson` | string | `[{"id","backend","title","kind":"direct|group|channel|notes","preview","lastActivityMs","unread":int,"muted":bool}]`, newest first |
| `messagesJson` | string | messages of the selected conversation, oldest first: `[{"id","sender","text","sentAtMs","fromMe":bool,"pending":bool,"failed":bool}]` |
| `currentConversation` | string | id of the selected conversation, `""` when none |
| `currentTitle` | string | title of the selected conversation |
| `presence` | string | own presence: `available busy dnd away brb offline unknown` |
| `connection` | string | `connected`, `reconnecting`, `offline` |
| `signInState` | string | `idle`, `waiting` (device code shown), `browser` (address wanted), `done`, `failed` |
| `signInUrl` | string | page the user opens |
| `signInCode` | string | device code to type there (empty for the browser flow) |
| `errorText` | string | last error, already translated; `""` when none |
| `language` | string | rw via `setLanguage`: `en`, `de` |
| `theme` | string | rw via `setTheme`: `system`, `light`, `dark` |
| `revision` | int | grows when texts change (language); pass it to `tr` so bindings refresh |
| `busy` | bool | a request is running |

## Invokables

| Call | Effect |
|---|---|
| `tr(key, revision) -> string` | Fluent text of the GUI (`locales/<lang>/gui.ftl`); key as in the file |
| `trArgs(key, argsJson, revision) -> string` | same with arguments, `{"n": 3}` |
| `beginSignIn(kind, browser)` | `kind` is `personal` or `work`; starts device code (or the browser flow) |
| `completeSignIn(address)` | browser flow: the address the user pasted; device code: `""` |
| `cancelSignIn()` | back to `idle` |
| `signOut(accountId)` | |
| `selectConversation(id)` | loads the history, marks it read |
| `sendMessage(text)` | to the selected conversation |
| `setPresence(name)` | `available busy dnd away brb offline auto` |
| `setLanguage(code)`, `setTheme(name)` | saved in the settings file |
| `clearError()` | |

## Rules

- Every visible text comes from `tr`/`trArgs` (Fluent). No literal UI text in QML.
- Colours, spacing, radii and fonts come from the `Theme` singleton only.
- Icons are Phosphor SVGs in `qml/assets/icons/`, tinted by the theme.
- `--demo` starts the app with synthetic backends (no network, no account) for
  screenshots and tests.
