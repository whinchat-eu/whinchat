# Third-party licences

## OST

Parts of the protocol layer are derived from OST.

Source:    https://github.com/RandyNorthrup/ost
Revision:  63b4564 (the state taken over from)
Copyright: (c) 2026 Randy Northrup
Licence:   MIT

Where the code lives: `crates/whinchat-backend-corp/`. The files keep their
original `SPDX-FileCopyrightText` and `SPDX-License-Identifier` lines.

### Taken over

Whole, with the tests that belong to them:

- `auth/`, `config/`, `trouter/`
- `net.rs`, `tls.rs`, `identity.rs`, `policy.rs`, `redact.rs`,
  `html_safe.rs`, `svg.rs`, `private_fs.rs`, `private_files.rs`,
  `log_file.rs`
- `api/`: `chat`, `chat_notes`, `chat_shared`, `chat_sync`, `channels`,
  `channel_meetings`, `messages`, `msgactions`, `team_create`, `teams`,
  `teams_strings`

Helper modules the files above cannot do without:

- `clock.rs`, `event_hub.rs`, `text.rs`, `test_support.rs`
- `api/`: `better_together`, `client`, `contacts`, `custom_emoji`,
  `directory`, `disk_cache`, `downloads`, `drive_speed`, `ecs`,
  `emoticons`, `files`, `link_unfurl`, `me`, `outbox`, `presence`,
  `reader_text`, `tabs`, `url_preview`

Cut down to the functions that are needed (the rest stays in OST):

- `task_guard.rs` (`AbortOnDrop` only)
- `api/`: `app_details`, `personal_files`, `quick_views`, `sharing`,
  `store_content`, `tab_add`
- `api/mod.rs`: the helper functions only (`path_segment`, `tag_attr`,
  `qt_picture_url`)

Data files: `src/api/share_contact_idcard.b64` (the payload of a message
the service expects) and `docs/security/policy.example.json`.

### Not taken over

`calling/`, `tui/`, the desktop app, icons and fonts, `api/channel_upload.rs`,
and every other `api/` module.

### Changes made

- Call handling is removed from `trouter/mod.rs` (call answering, room
  remote); a few small constants and functions of `calling/` moved to the
  modules that use them.
- State folders, keyring service, log files, the policy file path and the
  environment variables use the name `whinchat` / `WHINCHAT_` instead of
  `ost` / `OST_`, so that an installed OST is never read or written.
- `i18n.rs` is new: it returns the English source text until the Fluent
  based localisation replaces it. Five tests that need real localisation
  are marked `#[ignore]` until then.
- The feedback module (links to OST's repository) is not included.

The full MIT licence text follows below, as required by its terms.

---

MIT License

Copyright (c) 2026
Copyright (c) 2026 Randy Northrup

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
