# Conversations: the list in pages, title search, "@ me", pinned messages, threads, polls, reactions

Every feature here is gated by a capability of the account (`Capabilities`); a backend that
cannot do something does not show the control and the core answers "unsupported" if it is asked
anyway. Nothing is guessed from message text.

## The list in pages and the title search

The conversation list is not cut at a fixed number per account. A backend with
`Capabilities::conversation_paging` hands it out in pages of 50
(`Backend::conversations_page(account, cursor, limit)`, newest first; the cursor is opaque to
the interface and handed back unchanged). The core loads the first page when the account
connects, the next page of every account that has one when the list is scrolled near its end
(`Command::LoadMoreConversations`, at most one request per account at a time), and up to four
more in the background, one every two seconds, so that no service sees a burst at the start.
While an account has more, the list ends with "Loading more conversations …" instead of looking
complete (`App.conversationsMore`). A reload of the first page (a new conversation, a reconnect)
keeps the pages scrolled to. A backend without the capability keeps the old list of
`conversations(50)` and the list shows no "more".

The search field (three characters or more) shows the loaded conversations whose title holds
every word, above the message hits. Where an account's backend has
`Capabilities::conversation_search`, a button "Search all conversations on the servers" asks
`Backend::search_conversations` once per account (only on the person's click, at most 20 hits,
queries of at most 200 characters); what it finds joins the account's list, so it opens like any
other conversation, and is marked "found on the server" at the top of the hits (what was loaded
already stays a plain hit). "The servers found no other conversations with this name." says
when there was nothing new; when a service gives as many hits as asked for, the person is told
to type more of the name instead. Clearing the field and the panic lock end the search.

How each backend pages and searches:

| Backend | Pages | Title search |
| --- | --- | --- |
| Teams (corp) | the chat service already hands out every time slice (kept ten minutes); the pages are cut from the list of the first page, kept two minutes, no further request | over that whole list, in the backend |
| Nextcloud Talk | Talk lists all rooms in one answer; pages are cut from it (one request per first page) | over that list (the search term does not leave the program) |
| Mattermost | the channels of all teams in one answer (plus the read state); pages cut from it | over that list |
| Matrix | the joined rooms of the local store that sync keeps (at most 5,000); a room whose latest message is not known yet costs one request, at most 500 per listing as before, the others get it from sync | over that list |
| Telegram | TDLib: `loadChats` one page more, `getChats` up to the end of the page; the list ends only on TDLib's "all loaded" (404), a short load goes on; TDLib keeps to the service's limits | `searchChatsOnServer` (the query goes to Telegram) |
| Demo | the generated conversations (`WHINCHAT_DEMO_SCALE` up to 5,000) | over them |

A cursor that is too long (512 bytes) or that the backend did not write is refused with
`InvalidInput`; the list then ends where it is. The kept lists belong to the account that read
them and are dropped at sign-out.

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

## Pinned messages

Capability `pins`. Backend methods `pin_message`, `unpin_message` and `list_pinned` (oldest pin
first); a backend without them answers "unsupported" and does not set the capability.

- **Matrix.** The state event `m.room.pinned_events` (an event id list; the content is read
  defensively: only event-id-looking strings, no doubles, at most 50). Pinning sends the list
  with the id added, unpinning without it; the power levels of the room decide who may. The
  sync turns the state event into `Event::PinsChanged`, so a pin of someone else shows up.
- **Telegram.** `pinChatMessage` (for everyone, no notification) and `unpinChatMessage`; the
  list is `searchChatMessages` with the filter `searchMessagesFilterPinned`. Telegram sends no
  list of pins, so the interface asks again after its own change and when a conversation is
  opened; a pin of someone else shows when the conversation is opened the next time. In a group
  an administrator is needed; the refusal is shown as the error. EXPERIMENTAL like the rest of
  this backend.
- **Demo.** In memory, one seeded pin.
- Not Teams: the corporate backend has no pin in its interface.

The window: a bar above the history (`PinnedBar.qml`) shows the newest pin, a click jumps to
the message (`App.openMessage`) and moves on to the next one, a list button shows all, a cross
unpins. The message menu has "Pin message" or "Unpin message". The core keeps the pins of the
conversations shown (at most 8) in memory only; the privacy lock and a removed account clear
them.

## Threads

Capability `threads`. `Message::thread_root` is the root a message answers in; `send_in_thread`
sends an answer. A backend without the capability keeps plain quote replies: the core sends the
thread composer's text as a quote of the root.

- **Matrix.** `m.relates_to` of type `m.thread`; an answer carries the root as the fallback
  quote (`is_falling_back`), which is not shown as a quote.
- **Demo.** In memory; a seeded thread in one conversation.
- **Telegram:** not offered. A Telegram "thread" is a forum topic or a comment thread of a
  channel, not an answer chain on any message; starting one from the message menu would fail in
  most chats.
- **Teams, Talk:** not offered.

The window: the root of a thread shows a chip "3 replies" (counted from the shown messages),
an answer shows "In a thread"; both open `ThreadPanel.qml` on the right, which lists the root and
the answers shown so far and has a composer of its own (text only, no draft: the panic lock
empties it). The message menu has "Reply
in thread". A chat in a window of its own (`docs/windows.md`) has the same entries and its own
panel. Thread answers are also shown in the main history, so no message is hidden. The
panel is built from the messages that are loaded; older answers appear when older history is
loaded.

## Polls

Capability `polls`. Backend methods `create_poll`, `vote_poll` and `close_poll`; `Message::poll`
holds the poll of a message (`question`, `options` with `id`, `text`, `votes` and `mine`,
`multiple`, `closed`). `NewPoll::is_valid` is the one rule for what may be created: a question,
two to ten different answers, none empty or longer than 300 characters. The option ids belong to
the backend (Matrix: the answer ids of the poll event, Talk and Telegram: the position). The
voter's own vote is always set as a whole (`vote_poll` takes the full list of chosen ids; an empty
list withdraws it). A closed poll takes no vote (`Conflict`), several ids for a single-choice
poll are `InvalidInput`.

- **Matrix.** Poll start events are read in both the stable (`m.poll.start`) and the unstable
  spelling (`org.matrix.msc3381.poll.start`); a poll is sent with the unstable names, because
  that is what rooms of the current versions accept. Votes (`...response`) and the end event
  (`...end`) are counted per voter, the last vote of a voter wins, and only the creator can end a
  poll (the sender of the end event is checked). A poll with hidden results (`undisclosed`) shows
  no counts until it has ended. Bounds: 20 answers, 10 000 voters per poll. Only the answers
  that exist count; a vote for an unknown answer is dropped. Not tested against a real server.
- **Talk (Nextcloud).** Needs the server feature `talk-polls`. A poll is the chat message with
  the parameter `object` of the type `talk-poll`; the counts come from `GET .../poll/{token}/{id}`
  (the newest 20 polls of a list or batch are looked up, older ones show as plain text). Voting
  posts `optionIds`, closing is the server's `DELETE`. Other people's votes arrive through the
  `poll_voted` and `poll_closed` system messages (the first only for public polls); a poll that is
  created here is public (`resultMode` 0).
- **Telegram.** `sendMessage` with `inputMessagePoll`, `setPollAnswer` and `stopPoll`; the
  counts come as `updatePoll`, mapped to its message through the poll id. Polls are sent
  anonymous (nobody sees who voted for what, and a channel needs it). Questions and answers go
  out as plain strings, the form of TDLib 1.8.21 up to the one before 1.8.46; both shapes are
  read. EXPERIMENTAL like the rest of this backend.
- **Demo.** In memory, with one seeded poll; an own poll or vote comes back through the event
  stream like a service's.
- **Teams:** not offered.

The window: a poll shows as a card in its message (`PollCard.qml`): one button per answer with a
bar for its share and the count, a check on the own choice, the number of votes, and for the
author "Close the poll". A click on an answer votes (a second click takes the vote back; with
several answers a click adds or removes that one), Tab and Return work too. The "Create a poll"
button in the composer opens `PollDialog.qml`. Both are only usable when the account has the
capability (a poll that arrives without it shows its result and nothing else). The vote shows at
once and is replaced by the service's state (`Event::PollChanged`); a refusal puts the old counts
back and shows the error.

What the core does not do: a poll is not kept in the message cache (a cached message shows as its
question), and there are no polls in the "@ me" list or notifications.

## Reactions

Capability `reactions`, `Backend::react`, the `reactionsJson` role and `ReactionBar.qml` are older
than this document and unchanged. They are covered per backend (Talk and Teams with the mock
servers, Matrix by the timeline decoder, Telegram by the scripted TDLib), by the hub tests and by
`tst_messages.qml`; malformed reaction events (no key, no target, a wrong relation, absurd counts)
are tested to change nothing.
