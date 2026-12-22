# Teams (corporate backend)

This page holds what is specific to calls on the corporate backend. (The rest of the backend is
described in `docs/backend-contract.md`, `docs/calendar.md` and `docs/enterprise.md`.)

## Calls: a hint only

This program takes no part in Teams calls: the backend offers none (`call_audio`, `call_video`,
`call_screen_share` and `call_group` are off, no call button), it does not place or answer a call,
and its push socket does not register as a *calling endpoint* (`ListenOptions::CHAT_ONLY`:
`calling_socket` is off). A program that rang but could not answer would hold a call hostage from
the person's other devices.

The chat service still tells, as a message of type `Event/Call` in the chat, that a call started
or ended there (`callStarted`; `<ended/>` with the duration). The backend turns such a push into a
`CallEvent::Notice` (`crate::call_hint`, a hint with no call id), so the interface can say
"call on Teams, answer in the Teams app":

- started (`callStarted`, or an empty `partlist`): *in progress*;
- ended with a duration: *ended*; ended without one: *missed*, as Teams itself shows a missed call;
- the person's own calls (the message is from the account itself, a call started on another
  device), edits, deletions, streams (`48:`) and anything that is not a chat say nothing.

The text of the push is untrusted: the name is cut to 100 characters without control characters. The
chat service does not say whether a call carries video, so a hint says audio. The call history
(`48:calllogs`) is read by the call list as before and does not make hints.
