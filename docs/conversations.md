# Conversations: "@ me", pinned messages, threads, polls, reactions

Every feature here is gated by a capability of the account (`Capabilities`); a backend that
cannot do something does not show the control and the core answers "unsupported" if it is asked
anyway. Nothing is guessed from message text.

## "@ me" view

All messages that mention the person, from all accounts, in one list.

- **Source of truth.** A backend sets `Message::mentions_me` only where the service says that
  the signed-in user is mentioned: Matrix from `m.mentions.user_ids` (an edit can add or remove
  the mention), Talk from a mention parameter of type user or guest that is the own id, Telegram
  from a mention entity that names the own user id or from `contains_unread_mention`, Teams from
  the mention list of the message (tags included). The text is never searched for the name. Own
  and deleted messages never count.
- **Where it is.** The `@` button in the rail (with a badge), the command palette ("Show
  mentions of me") and Ctrl+Shift+M. The list is grouped by conversation, the conversation with
  the newest mention first, the mentions of a group newest first. A row jumps to the message
  (`App.openMessage`, also from the encrypted cache when the account is offline) and marks the
  conversation seen. "Mark as seen" works per conversation, "Mark all as seen" for everything.
- **Badge.** Counts the unseen mentions of conversations that are not muted and not held back
  by a focus profile. Muted or held-back conversations are listed (marked "quiet") but do not
  count. This does **not** change the notification policy; notifications follow the rules in
  `docs/contacts-focus.md` as before. A mention in the conversation that is open in the focused
  pane is seen at once.
- **What is stored.** The list is rebuilt from messages as they arrive and from the encrypted
  message cache (`CachedMsg.mentions_me`, see `docs/cache.md`), so no new clear text exists.
  Only the "seen" marks are written: `mentions-seen.json` beside the drafts file holds account
  keys, conversation ids and times, never texts or names; it is bounded (2000 marks) and removed
  by "delete all data" and when an account is removed. The in-memory list is bounded (500) and
  is cleared by the privacy lock.
- **Texts.** The `mentions-*`, `cmd-mentions-show` and `shortcut-mentions` keys of `gui.ftl`.
