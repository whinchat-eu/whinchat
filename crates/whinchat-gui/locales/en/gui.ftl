# Texts of the Qt Quick GUI. The core adds core.ftl (error-*, presence-* names).

app-name = Whinchat
busy-label = Working…
copied = Copied
dismiss = Dismiss
field-clear = Clear

## Sign-in
sign-in-title = Sign in to Whinchat
sign-in-subtitle = Which kind of account do you want to connect?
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
accounts-active = Active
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
presence-menu-tip = Change your status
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
theme-system = System
theme-light = Light
theme-dark = Dark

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
