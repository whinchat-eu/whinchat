## Texts of the GUI core: error messages and presence names.
## English is the source language and the fallback.

error-generic = Something went wrong. Please try again.
error-not-signed-in = You are not signed in.
error-session-expired = Your sign-in has expired. Please sign in again.
error-sign-in-declined = The sign-in was declined.
error-sign-in-expired = The sign-in code has expired. Please start again.
error-sign-in-blocked = Your organisation or the service does not allow this sign-in.
error-network = The service could not be reached. Check your connection.
error-rate-limited = The service is limiting requests. Please try again in a moment.
error-not-found = The conversation could not be found.
error-permission-denied = You are not allowed to do this.
error-invalid-input = This input is not valid.
error-unsupported = This is not supported.
error-stepwise-blocked = Telegram is not set up or cannot go on here. It needs your own API ID and API hash from Telegram (see docs/telegram.md).
error-stepwise-unsupported = Telegram's library (TDLib, libtdjson) was not found on this computer. Install it first (see docs/telegram.md).
error-stepwise-invalid-input = That input was not accepted. Check it and try again.
error-insecure-connection = This connection is not protected, so it was blocked. You can allow it in the account settings.
error-account-exists = This account is already added.

presence-available = Available
presence-busy = Busy
presence-dnd = Do not disturb
presence-away = Away
presence-brb = Be right back
presence-offline = Offline
presence-unknown = Unknown

core-area-suggest-work = Work
core-area-suggest-private = Private

## Messages: reactions and file transfers.

error-reaction-rejected = The service does not accept this reaction here.
attach-error-too-big = This file is { $size } and the limit is { $limit }.
attach-error-not-file = Only regular files can be sent.
attach-error-unreadable = The file could not be read.
attach-error-no-staging = The file is too big to send in this setup because the account has no folder for large files.
attach-error-save = The file could not be saved. Check the free space and the folder.
attach-error-refused-up = The service refused this file. It may be too big or of a type that is not allowed.
attach-error-refused-down = The service did not hand out this file. It may be too big.
attach-error-off = Files are switched off for this account.

error-policy-backend = Your organisation does not allow this kind of account.
error-policy-server = Your organisation does not allow this server.
error-policy-locked = This setting is managed by your organisation.
error-policy-plugins = Your organisation does not allow plugins.
error-policy-strict = Your organisation's policy has an error. No accounts can be added until it is fixed.
error-policy-quantum = Your organisation requires quantum-safe connections, and this service cannot make one.
error-policy-proxy = Your organisation requires a proxy, and this service cannot be given one.

## OpenPGP: reasons a message was not sent.

error-pgp-disabled = This conversation is set to OpenPGP and OpenPGP is switched off, so nothing was sent. To write in plain text here, switch OpenPGP on again and off in this conversation.
error-pgp-no-own-key = Not sent: you have no own OpenPGP key. Import one in the settings.
error-pgp-no-recipients = Not sent: no one was chosen who can read the message. Open the OpenPGP button next to the message field.
error-pgp-key-change = Not sent: a different key appeared for a recipient. Decide about it in the OpenPGP settings first.
error-pgp-expired = Not sent: a key has expired.
error-pgp-revoked = Not sent: a key was revoked.
error-pgp-blocked = Not sent: a chosen key is blocked. Choose another key or change its trust level.
error-pgp-unknown-recipient = Not sent: a chosen key is no longer in the list.
error-pgp-no-encryption-key = Not sent: a key cannot be used to encrypt.
error-pgp-locked = Not sent: your key needs its passphrase or PIN. Enter it and send again.
error-pgp-unavailable = Not sent: the OpenPGP keys are not available right now (locked, the key list missing or unreadable, or the key store did not answer). Nothing is sent in the clear.
error-pgp-lost = Not sent: the OpenPGP key list is missing, does not open or is older than the last one, or the keyring did not answer. It held which conversations use OpenPGP, so nothing is sent until that is settled, and nothing in the clear. Settings > OpenPGP says what to do: first put back a copy of the key list (or unlock the keyring), otherwise start with an empty one.
error-pgp-too-large = Not sent: the message is too long to encrypt (at most 128 KiB).
error-pgp-token = Not sent: the GnuPG agent or the token did not sign. Check that it is plugged in and unlocked.
error-pgp-failed = Not sent: the message could not be encrypted.
error-pgp-files = Files are not encrypted by OpenPGP, so none is sent in this conversation. Switch OpenPGP off here to send it.
error-pgp-poll = Polls are not encrypted by OpenPGP, so none is sent in this conversation. Switch OpenPGP off here to send it.

# Pictures and voice messages: reasons the core gives (docs/media.md)
viewer-error-off = files are not available for this account
viewer-error-too-large = the picture is too large
viewer-error-unavailable = the decoder is not available
viewer-error-fetch = the file could not be fetched
viewer-error-failed = the picture could not be decoded
viewer-error-unsupported = this kind of picture is not supported
voice-error-off = Voice messages are not available here.
voice-error-too-long = The voice message is too long.
voice-error-unavailable = The decoder is not available.
voice-error-fetch = The voice message could not be fetched.
voice-error-encode = The recording could not be prepared for sending.
voice-error-unsupported = This audio format is not supported. Only Opus in Ogg can be played.
voice-error-bad = The voice message is damaged and cannot be played.
voice-error-short = The recording is too short.
voice-error-no-output = No sound output was found.
voice-error-no-input = No microphone was found, or access to it is not allowed.
voice-error-output = The sound output failed.
voice-error-input = The microphone failed.

## Problems: what to do next, shown under the reason (core/errinfo.rs).

error-storage = Your changes could not be saved to the disk. They stay until you close Whinchat.
error-profile-aside = A file of your profile could not be read. It was moved aside unchanged (its name now ends in .unreadable), and Whinchat uses the defaults in its place.
error-ctx-send = Your message was not sent.
error-ctx-sign-in = The sign-in did not work.
error-next-generic = Try again. If it keeps happening, save a support bundle under Settings > Help and support and pass it to whoever helps you.
error-next-sign-in-again = Open Settings > Accounts, pick the account and sign in again.
error-next-sign-in-declined = Start the sign-in again and allow it on the page of the service.
error-next-sign-in-expired = Start the sign-in again and enter the code before it runs out.
error-next-organisation = Ask the person who looks after the accounts or the computers of your organisation.
error-next-network = Check your internet connection and try again. Whinchat connects again by itself when the network is back. If it never connects, check the server address; a server with a certificate of your organisation needs its authority under Settings > Network.
error-next-rate-limited = Wait a minute, then try again.
error-next-not-found = Choose the conversation again from the list. It may have been deleted, or you may have left it.
error-next-permission = Ask someone who manages the conversation or the account, or use another account.
error-next-input = Check what you typed and try again.
error-next-unsupported = This service does not offer it. Use another account or the app of the service.
error-next-insecure = Check the server address. Allow the connection in the account settings only if you trust this network.
error-next-account-exists = Pick another account, or first remove the old one under Settings > Accounts.
error-next-storage = Free some space on the disk and check that the data folder can be written to, then try again.

# Whinchat-to-Whinchat encryption (MLS, experimental)
error-mls-off = This conversation has an encrypted session, and the Whinchat encryption is switched off. Nothing was sent. End the session in the bar above the message field to write in plain text.
error-mls-unreadable = The state of the Whinchat encryption could not be read, so nothing is sent in plain text. The bar above the message field says what to do: put back a copy of the state, or start again.
error-mls-waiting = The other side has not accepted the encrypted chat yet. Nothing was sent; nothing is sent in plain text meanwhile.
error-mls-crossed = You both started an encrypted chat at the same time, and the other side's invitation counts. Accept it in the bar above the message field. Nothing was sent; nothing is sent in plain text meanwhile.
error-mls-broken = The encrypted session has to be rebuilt first. Nothing was sent.
error-mls-state = That is not possible in the current state of the encrypted session.
error-mls-too-large = The message is too long for an encrypted message (at most 8000 bytes). Nothing was sent.
error-mls-failed = The message could not be encrypted. Nothing was sent.
error-mls-required = Your organisation requires the encryption; the session cannot be ended.
error-mls-send = The message of the encrypted session could not be sent. Try again.
error-mls-not-here = Whinchat encryption works only in one-to-one chats of Nextcloud Talk and Mattermost.
error-mls-blocked = The other side's key is blocked in Keys and trust: no encrypted chat with it.
error-mls-files = Files, voice messages and polls are not encrypted by the Whinchat encryption, so none is sent in this conversation.
mls-row-invitation = Invitation to an end-to-end encrypted chat. Accept or decline it above the message field.
mls-row-started = The encrypted chat has started.
mls-row-declined = The invitation to an encrypted chat was declined.
mls-row-ended = The encrypted chat was ended.
mls-row-renewed = The keys of the encrypted chat were renewed.
mls-row-waiting = Encrypted message: waiting for the key renewal it needs.
mls-row-out-of-step = Encrypted message that does not fit the session: the session is out of step.
mls-row-damaged = Encrypted message that could not be read (changed, cut or already read).
mls-row-other-session = Encrypted message of another or an earlier session; it cannot be read here.
mls-row-other-device = Encrypted message sent from another device or before a restore; it cannot be read here.
mls-row-ignored = Message of an earlier encrypted chat.
mls-row-own-invite = You invited to an end-to-end encrypted chat.
mls-row-own-accept = You accepted the encrypted chat.
mls-row-own-decline = You declined the encrypted chat.
mls-row-own-end = You ended the encrypted chat.
mls-row-own-renewal = Your keys of the encrypted chat were renewed.
