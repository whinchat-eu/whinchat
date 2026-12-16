# Texts of the Qt Quick GUI. The core adds core.ftl (error-*, presence-* names).

app-name = Whinchat
busy-label = Working…
copied = Copied
dismiss = Dismiss
field-clear = Clear

## Sign-in
sign-in-title = Sign in to Whinchat
sign-in-subtitle = Which account do you want to connect?
sign-in-kind-personal = Personal account
sign-in-kind-personal-hint = For your private chats
sign-in-kind-work = Work account
sign-in-kind-work-hint = For your organisation
sign-in-back = Back
sign-in-cancel = Cancel
sign-in-code-title = Enter this code
sign-in-code-intro = Open the page below on any device and type the code there.
sign-in-code-label = Device code
sign-in-code-waiting = Waiting for you to finish in the browser…
sign-in-page-label = Page to open
sign-in-open-page = Open page
sign-in-copy-link = Copy link
sign-in-copy-code = Copy code
sign-in-switch-browser = Trouble with the code? Sign in in a window
sign-in-browser-title = Sign in with the browser
sign-in-browser-intro = Open the page and sign in. Then copy the address from the browser's address bar and paste it below.
sign-in-address-label = Address from the browser
sign-in-address-placeholder = Paste the address here
sign-in-continue = Continue
sign-in-failed-title = Sign-in did not work
sign-in-failed-hint = Check your connection and try again.
sign-in-try-again = Try again

## Accounts
accounts-title = Accounts
accounts-add = Add account
accounts-sign-out-named = Sign out { $name }
account-kind-work = Work
account-kind-personal = Personal

## Conversations
conversations-title = Conversations
conversations-search = Search conversations
conversations-empty = No conversations yet
conversations-empty-hint = New chats will show up here.
conversations-no-match = Nothing matches your search
conversation-muted = Muted
unread-count =
    { $n ->
        [one] { $n } unread message
       *[other] { $n } unread messages
    }

## Messages
messages-select = Select a conversation
messages-select-hint = Pick one from the list to read and write.
messages-empty = No messages yet
messages-empty-hint = Write the first one below.
messages-back = Back to conversations
message-from-me = You
message-pending = Sending…
message-failed = Not sent
time-today = Today
time-yesterday = Yesterday
composer-placeholder = Write a message…
composer-send = Send
composer-send-hint = Send (Enter), new line (Shift+Enter)

## Status and connection
presence-auto = Automatic
connection-reconnecting = Reconnecting…
connection-offline = You are offline.

## Settings
settings-open = Settings
settings-title = Settings
settings-close = Close
settings-language = Language
settings-theme = Appearance
language-name-en = English
language-name-de = Deutsch
language-name-fr = Français
theme-system = System
theme-light = Light
theme-dark = Dark
theme-high-contrast-light = High contrast light
theme-high-contrast-dark = High contrast dark
theme-solarized-light = Solarized light
theme-solarized-dark = Solarized dark
settings-accent = Accent colour
settings-accent-hint = Used for buttons, links and the selection. Whinchat adjusts it when the text on it would be hard to read.
accent-reset = Use the colour of the theme
accent-contrast-ok = The colour is readable. Text on buttons: { $fill }:1. Links: { $link }:1.
accent-contrast-fill = Buttons use { $color } instead, so their text stays readable ({ $ratio }:1, at least { $min }:1 is needed).
accent-contrast-link = Links use { $color } instead, so they stay readable on the background ({ $ratio }:1, at least { $min }:1 is needed).

conversation-notes = Notes
sign-in-browser-hint = The page may remove the sign-in answer from the address right away. If the address has no "#code=" part, open the browser's developer tools (F12), choose the Network tab, tick "Preserve log" and sign in again. Then copy the "Location" value of the last redirect, or just the part after "#", and paste it here. The device code is the easier way.
sign-in-use-device-code = Use a device code instead of a sign-in window
sign-in-window-title = Sign in to your account
sign-in-address-instead = Paste an address instead

webauthn-title = Security key
webauthn-touch = Insert your security key and touch it.
webauthn-touch-hint = You can plug the key in now, even if the page asked a moment ago. This window goes on by itself.
webauthn-pin-intro = Enter the PIN of your security key.
webauthn-pin-label = PIN of the security key
webauthn-pin-wrong = The PIN is wrong. Try again.
webauthn-pin-short = The PIN is too short.
webauthn-pin-locked = The key is locked. Remove it, plug it in again and retry.
webauthn-pin-invalid = The PIN has characters the key does not accept.
webauthn-pin-same = The new PIN must differ from the current one.
webauthn-pin-attempts = Attempts left: { $n }
webauthn-account-intro = Which account do you want to use?
webauthn-fail-timeout = The key did not answer in time. Try again.
webauthn-fail-not-registered = This key is not registered for this account. Try another key or sign in with a password.
webauthn-fail-pin-blocked = The PIN of the key is blocked. Use another way to sign in.
webauthn-fail-removed = The key was removed while you entered the PIN. Plug it in again and retry.
webauthn-fail-other = The key could not be used. Try again or sign in another way.

## Areas and rail
rail-all = All
rail-add-area = Add area
area-add = Add area
area-add-title = New area
area-rename = Rename
area-rename-ok = Rename
area-rename-title = Rename area
area-name-label = Name of the area
area-delete = Delete
area-delete-title = Delete area?
area-delete-text = The area "{ $name }" will be deleted. Its accounts and chats stay, the accounts just belong to no area any more.
area-rename-named = Rename { $name }
area-delete-named = Delete { $name }
area-accounts =
    { $n ->
        [one] { $n } account
       *[other] { $n } accounts
    }
areas-intro = Areas group your accounts, for example Work and Private. Choose an area on the left to see only its chats. You put an account into an area in the account's settings.

## Settings pages
settings-page-general = General
settings-page-accounts = Accounts
settings-page-areas = Areas
settings-page-security = Security
settings-page-privacy = Privacy
settings-page-connections = Connections

## Account settings
account-label = Name
account-backend-name = Name at the service: { $name }
account-abbr = Abbreviation
account-abbr-hint = 1 to 3 characters, shown in the badge of the account.
account-color = Colour
account-color-hex = Colour as hex code
account-color-invalid = Use a hex code like #3A6593.
account-area = Area
account-area-none = No area
account-protection = Connection
account-allow-unprotected = Allow unprotected connections
account-allow-unprotected-hint = Messages of this account may then travel without encryption. Only for servers you trust completely.
account-data-sheet = Data sheet
account-sign-out = Sign out
account-sign-out-title = Sign out and remove the account?
account-sign-out-text = { $account } will be signed out and removed from Whinchat. You can add it again later.
account-suggested = This account is new. Whinchat suggested a name, colour, abbreviation and area. Change them if you like.
account-state-connecting = Connecting…
account-state-connected = Connected
account-state-reconnecting = Reconnecting…
account-state-offline = Offline
account-state-blocked = Blocked

## Adding an account
backend-corp = Microsoft Teams
backend-corp-hint = Work or personal account
backend-talk = Nextcloud Talk
backend-talk-hint = On your own or your organisation's server
sign-in-server-label = Server address
sign-in-server-placeholder = cloud.example.org
sign-in-server-hint = The address you use to open Nextcloud in the browser. Next, a page opens where you approve Whinchat.
sign-in-other-service = Choose another service
sign-in-login-flow-intro = Open the page below, sign in and approve Whinchat. This window continues on its own.
sign-in-browser-instead = Open in the browser instead

## Blocked connections
blocked-title = { $account } is blocked
blocked-text = The connection is not protected, so Whinchat did not make it.
blocked-details = Details
unprotected-allow-anyway = Allow anyway
unprotected-warn-title = Allow an unprotected connection?
unprotected-warn-text = Without protection, everyone on the network between you and the server can read and change your messages and see the sign-in data of { $account }. Allow this only if you know why the server has no encryption and accept the risk. You can switch it off again in the settings of the account.

## Dialogs
dialog-cancel = Cancel
dialog-close = Close
dialog-type-word = Type "{ $word }" to confirm.

## Protection levels
level-unprotected = Unprotected
level-unprotected-hint = Messages are sent without encryption.
level-encrypted = Encrypted
level-encrypted-hint = Protected in transit. The provider can read messages.
level-e2e = End-to-end encrypted
level-e2e-hint = Only the participants can read messages.
level-quantum = Quantum-safe
level-quantum-hint = End-to-end encrypted with post-quantum cryptography.
level-unknown = Unknown
level-unknown-hint = The service did not report how this connection is protected.

## Security
security-title = How this connection is protected
security-yes = Yes
security-no = No
security-unknown = Unknown
security-not-reported = The service did not report how this connection is protected, so Whinchat cannot say more.
security-transport = Connection to the server
security-transport-secure = The connection to the server is encrypted. Nobody on the way can read it.
security-transport-insecure = The connection to the server is not encrypted. Anyone on the network path can read and change what is sent.
security-tls-version = Encryption protocol
security-key-exchange = Key exchange
security-post-quantum = Post-quantum cryptography
security-host = Server
security-e2e = Between you and the other participants
security-e2e-enabled = End-to-end encryption
security-e2e-method = Method
security-verification = Verification of the other side
security-verification-not-applicable = Not applicable
security-verification-unverified = Not verified
security-verification-verified = Verified
security-verification-unknown = Unknown
security-e2e-off = End-to-end encryption is off. The provider of the service can read your messages.
security-e2e-off-plain = End-to-end encryption is off.
security-policy = Your decision
security-policy-allowed = You allowed unprotected connections for this account.
security-require-quantum = Only quantum-safe connections
security-require-quantum-hint = Whinchat then only connects when the connection to the server uses post-quantum cryptography. Other connections are blocked.
security-accounts = Connection of each account
security-legend = What the symbols mean

## Privacy
privacy-external-on-click = Load external content only on click
privacy-external-on-click-hint = Images, link previews and GIFs from other servers are fetched only after you click "Load". Until then the other server does not learn that you read the message.
privacy-hide-notification-text = Notifications without message text
privacy-hide-notification-text-hint = Notifications only say that something new arrived.
privacy-accounts = Per account
privacy-read-receipts = Send read receipts
privacy-read-receipts-hint = Others can see when you have read their messages.
privacy-typing = Show when I am typing
privacy-typing-hint = Others can see that you are writing.
privacy-delete-intro = Remove every file Whinchat saved on this device and sign out of all accounts.
privacy-delete-all = Delete all local data…
privacy-delete-title = Delete all local data?
privacy-delete-text = All accounts are signed out and everything Whinchat saved on this device is deleted: settings, areas, colours and caches. This cannot be undone. Messages at the services are not affected.
privacy-delete-word = DELETE
privacy-delete-confirm = Delete everything

## Data sheet and connections
sheet-title = Data sheet: { $account }
sheet-intro = What this account sends, to which servers and what kind of data. Optional parts can be switched off.
sheet-hosts = Servers
sheet-categories = Data
sheet-third-party = Third party
sheet-optional = Use this feature
sheet-optional-hint = Optional. If you switch it off, nothing is sent for it.
sheet-required = Needed for the account to work.
feature-account = Account and sign-in
feature-messages = Messages
feature-contacts = Contacts
feature-presence = Status
feature-files = Files
feature-calendar = Calendar
feature-link-previews = Link previews
feature-gifs = GIFs
feature-external-images = External images
feature-read-receipts = Read receipts
feature-typing = Typing indicator
category-account = Account data
category-messages = Messages
category-contacts = Contacts
category-presence = Status
category-files = Files
category-calendar = Calendar
category-metadata = Technical data (addresses, times)
traffic-intro = Connections Whinchat made in the last 24 hours, newest first. Only where to and how much, never the content.
traffic-clear = Clear list
traffic-empty = No connections in the last 24 hours
traffic-sent = Sent
traffic-received = Received

## External content, composer, status
external-image-from = External image from { $host }
external-preview-from = Link preview from { $host }
external-link-from = Link to { $host }
external-hint = Nothing is loaded until you click.
external-load = Load
external-load-named = Load content from { $host }
external-failed = The content could not be loaded.
composer-writing-as = Writing as { $account }
presence-menu-tip-account = Change your status for { $account }
presence-menu-tip-all = Change your status for all accounts

## Status sync
statussync-title = Status sync
statussync-intro = Your status (available, busy, away, …) can follow between your accounts. Nothing is shared until you switch it on here. A status that was copied from another account is never passed on again.
statussync-share = Share my status with other accounts
statussync-share-hint = When you change your status for this account, accounts that follow get the same status.
statussync-follow = Follow the status of other accounts
statussync-follow-hint = When you change your status on an account that shares it, this account gets the same status.

## Backup (export and import of settings)
settings-page-backup = Backup
settings-io-intro = Save your settings to a file, or load them from one. The file holds the look and privacy settings, your areas, and the names, colours and choices of your accounts. It never holds passwords, tokens, messages or other data.
settings-io-signin-note = Accounts from a file are created signed out. You sign in to each of them again. No sign-in data is ever read from a file.
settings-io-export = Export settings…
settings-io-import = Import settings…
settings-io-choose-export = Save settings as
settings-io-choose-import = Choose a settings file
settings-io-filter = Settings files (*.json)
settings-io-exported = Saved as { $file }.
settings-io-preview-title = Import from { $file }
settings-io-preview-hint = Nothing has changed yet. Check the list, then apply or cancel.
settings-io-nothing = This file changes nothing.
settings-io-count-added = { $n } added
settings-io-count-changed = { $n } changed
settings-io-count-removed = { $n } removed
settings-io-group-settings = Settings
settings-io-group-areas = Areas
settings-io-group-accounts = Accounts
settings-io-change-added = Added
settings-io-change-changed = Changed
settings-io-change-removed = Removed
settings-io-on = on
settings-io-off = off
settings-io-policy-refused = { $n } account(s) in the file asked for unprotected connections. That is never taken from a file. Switch it on in the account's own settings if you want it.
settings-io-apply = Apply
settings-io-cancel = Cancel
settings-io-applied = Imported. Accounts from the file wait for you to sign in: see Accounts.
settings-io-undo = Undo last import
settings-io-undone = The last import was taken back.
settings-io-undo-hint = The settings from before the last import are kept until the next import.
settings-io-placeholders = Waiting for sign-in
settings-io-placeholder-hint = From a settings file. Sign in to use this account.
settings-io-placeholder-signin = Sign in
settings-io-placeholder-remove = Remove
settings-io-key-language = Language
settings-io-key-theme = Theme
settings-io-key-accent = Accent colour
settings-io-key-require-quantum-safe = Only quantum-safe connections
settings-io-key-load-external-on-click = External content on click
settings-io-key-notification-hide-content = Notifications without text
settings-io-field-new = new, signed out
settings-io-field-label = name
settings-io-field-abbr = abbreviation
settings-io-field-color = colour
settings-io-field-area = area
settings-io-field-privacy = privacy
settings-io-field-policy = protection
settings-io-field-sync = status sync
settings-io-error-unreadable = The file could not be read.
settings-io-error-too-big = The file is too big for a settings file.
settings-io-error-not-ours = This is not a Whinchat settings file.
settings-io-error-too-new = The file is from a newer version of Whinchat.
settings-io-error-no-backup = There is nothing to undo.
settings-io-error-write = The file could not be written. Nothing was changed.

## Update check
update-title = Check for updates
update-intro = Whinchat can look once a day whether a newer version exists. It only shows a notice. It never downloads or installs anything.
update-sent = What is sent: one request to the releases page of this project on GitHub (api.github.com), named "whinchat-update-check". No account, device or personal identifier. GitHub sees your IP address, as any website does.
update-switch = Check for updates
update-switch-hint = Off until you switch it on.
update-data-sheet = Show data sheet
update-available = Version { $version } is available
update-open = Open the release page
feature-updates = Update check
sheet-app-name = Whinchat
