# Requests from the QML side to the GUI contract

The QML in `crates/whinchat-gui/qml` is written strictly against
`docs/gui-contract.md`. Where the contract is silent, the QML made an assumption
(listed here) so that nothing is invented silently. None of these blocks the UI.

## Needs

1. **External content of a message.** `MessagesModel` has no role that says a message
   carries an external image, GIF or link preview. Assumption: QML finds `http(s)`
   addresses in `text` (`Util.externalUrls`) and shows the placeholder with the "Load" button
   (`unlockExternal`) for a backend with server-side link previews. After the click a link
   shows host and address only, there is no preview data to show. QML never loads a picture
   from such an address (see "External content" in `docs/gui-contract.md`).
   Wanted: roles such as `externalKind`, `externalUrl`, `previewTitle`, `previewText`
   (and the fetch going through the backend, so the connection shows up in `TrafficModel`).
2. **Backend names.** `backendsJson` carries only the `id`. QML looks up the Fluent keys
   `backend-<id>` and `backend-<id>-hint` (present for `corp` and `talk`); an unknown id is
   shown as it is. Wanted: an optional `name` in `backendsJson` as fallback.
3. **Row data of a single account.** Models offer `idAt(row)` (first role) only. The
   screens that need the row of one `accountId` (account page, privacy page) read it from
   the model rows themselves (`Repeater`/`Loader`), which is fine. If the core ever adds
   `App.accountCount`, the conversation list would use it instead of counting a hidden
   `Repeater` over `AccountsModel`.

## Notes (no change needed, but the bridge must keep them true)

- The roles `state` (`AccountsModel`) and `enabled` (`DataSheetModel`) clash with the
  `Item` properties of the same name. Delegates therefore read these rows through
  `required property var model` (`model.state`, `model.enabled`). The role `id` of
  `MessagesModel` is read as `model.id` for the same reason. The role names stay as in the
  contract.
- `ListView.count` does not announce a change that evens out within one event (all rows
  removed, new rows inserted in the same bridge call). QML counts rows from the model's
  `rowsInserted`/`rowsRemoved`/`modelReset` signals, so the bridge must emit them as
  documented.
- Nextcloud Talk sign-in (`needsServer`): QML shows the embedded page for
  `App.signInUrl` and never calls `completeSignIn`. It expects `signInState` to become
  `done` (and `lastAddedAccount` to be set) when the core's poll of the Login Flow
  succeeds.
- `deleteAllLocalData()` is followed by `signedIn == false`; the settings close
  themselves on that change.
- Capabilities used so far: `currentCapPresence` (presence menu), `currentCapLinkPreviews`
  (link preview placeholders), per account `capReadReceipts` and `capTypingIndicator`
  (privacy page). `calendar`, `calls`, `reactions` and `attachments` have no UI yet (the
  contract has no actions for them), so there is nothing to hide.
