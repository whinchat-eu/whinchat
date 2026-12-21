# Transcripts of TDLib's JSON interface

Hand-written (from TDLib's published `td_api.tl` and documentation, not recorded
from a real account) scripts for `examples/fake_tdjson.rs`, the fake `libtdjson`
of the tests. Every name, number and text in them is synthetic. The fake
replays them, so the tests prove that this backend sends the requests a real
TDLib expects and reads the shapes a real TDLib is documented to send; they do
not prove that a real TDLib behaves like these files. See `docs/telegram.md`.

A test composes a script from fragments (`start` of the first one, `rules` of
all, in order; the first matching rule wins). The script format is described
at the top of `examples/fake_tdjson.rs`.

| File | What it scripts |
|---|---|
| `start_new.json` | A fresh database: parameters (checked: API id, no test DC, key present), then the phone number is asked for |
| `start_stored.json` | A database with a session: parameters, then ready at once |
| `phone.json` | The phone number is taken, the code is asked for (60 s until it can be sent again); a bad number is refused |
| `code_plain.json` | The right code signs in; any other is `PHONE_CODE_INVALID`; `resendAuthenticationCode` asks for the code again |
| `code_2fa.json` | The right code leads to the two-step password (with a hint) |
| `password.json` | The right password signs in; any other is `PASSWORD_HASH_INVALID` |
| `account.json` | `getMe`, `setAutoDownloadSettings`, `logOut` with the closing updates |
| `chats.json` | Chat list, history, send, edit, delete, reaction, read mark and the updates that follow |
