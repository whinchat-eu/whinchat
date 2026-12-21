## Texts of the corporate backend. English is the source language.
##
## Placeholders: `%1`, `%2`... stand for the words the code fills in (they may
## be reordered in a translation); `{ $n }` is a count. The `.rs` side maps
## each catalogue id of the original service to a message id here: see
## `src/i18n.rs` (`MESSAGES`).


## Chat titles

title-unknown = Unknown
title-just-me = Just me
title-event-group = Event group: %1
title-planning-group = Planning group: %1
title-self-chat = %1 (You)

## Chat list previews

preview-card = Sent a card
preview-recording-started = Recording has started
preview-recording-stopped = Recording has stopped
preview-recording-ready = Recording is ready
preview-user-joined = User joined
preview-bot-added = Bot added
preview-user-added = User added
preview-transcript-ready = Transcript is available
preview-loop = Loop component
preview-image = Sent an image
preview-video = 🎥 Video
preview-forwarded = Forwarded a message

## Recordings

recording-auto-started = Recording started automatically, as the organizer has set it up.
recording-started-by = %1 started recording.
recording-started = Recording has started
recording-stopped-by-saving = %1 stopped recording. The recording is being saved…
recording-stopped-saving = Recording stopped. The recording is being saved…
recording-transcript = Transcript
recording-stopped = Recording stopped.
recording-stopped-by = %1 stopped recording.
recording-saved = The recording was saved to OneDrive
recording-saved-to = The recording was saved to the OneDrive of %1
recording-expires =
    { $n ->
         [0] and expires today.
         [one] and expires in 1 day.
        *[other] and expires in { $n } days.
    }

## Event and planning group chats

backroom-event-self-joined = %1 joined the event group chat %2, for organizers, presenters and helpers of the event.
backroom-planning-self-joined = %1 joined the planning group chat %2, for organizers, presenters and helpers of the meeting.
backroom-event-joined-one = %1 and %2 joined the event group chat %3, for organizers, presenters and helpers of the event.
backroom-planning-joined-one = %1 and %2 joined the planning group chat %3, for organizers, presenters and helpers of the meeting.
backroom-event-joined-more = %1, %2 and %3 joined the event group chat %4, for organizers, presenters and helpers of the event.
backroom-planning-joined-more = %1, %2 and %3 joined the planning group chat %4, for organizers, presenters and helpers of the meeting.
others-count =
    { $n ->
         [one] 1 other
        *[other] { $n } others
    }

## Membership events

member-added-one = %1 added %2 to the chat.
member-added-two = %1 added %2 and %3 to the chat.
member-added-history-one =
    { $n ->
         [0] %1 added %2 to the chat and shared the whole chat history.
         [one] %1 added %2 to the chat and shared the history of the last day.
        *[other] %1 added %2 to the chat and shared the history of the last { $n } days.
    }
member-added-history-two =
    { $n ->
         [0] %1 added %2 and %3 to the chat and shared the whole chat history.
         [one] %1 added %2 and %3 to the chat and shared the history of the last day.
        *[other] %1 added %2 and %3 to the chat and shared the history of the last { $n } days.
    }
member-left = %1 left the chat.
member-left-two = %1 and %2 left the chat.
member-removed-one = %1 was removed from the chat.
member-removed-two = %1 and %2 were removed from the chat.
member-removed-by-one = %1 removed %2 from the chat.
member-removed-by-two = %1 removed %2 and %3 from the chat.
member-invited-one = %1 was invited to the meeting.
member-invited-two = %1 and %2 were invited to the meeting.
member-joined-one = %1 joined the conversation.
member-joined-two = %1 and %2 joined the conversation.
member-lobby-one = %1 is waiting in the lobby.
member-lobby-two = %1 and %2 are waiting in the lobby.
member-access-lost-one = %1 can no longer access the chat.
member-access-lost-two = %1 and %2 can no longer access the chat.

## Other chat events

group-name-removed = %1 removed the name of this group chat.
meeting-named = %1 set the meeting name to %2.
group-renamed = %1 renamed the group to %2.
layout-threads = The layout was changed to threads.
layout-posts = The layout was changed to posts.
group-picture-changed = %1 changed the group picture.
display-name-changed = %1 changed their display name to %2.
app-added = %1 added %2 here.
agent-added = %1 was added to the channel.
notes-created = Notes were created in this chat.

## Meeting chat settings

policy-chat-on = Chat was turned on for this meeting.
policy-chat-off = Chat was turned off for this meeting.
policy-during-meeting-organizer = Chat is on during the meeting only, as the organization's policy requires.
policy-external-limited = External participants may not be able to use the meeting chat, because of the organization's policy.
policy-external-limited-during-meeting = External participants may not be able to use the meeting chat, and chat is on during the meeting only, because of the organization's policy.
policy-during-meeting = Chat is on during the meeting only.

## Sending messages

send-failed = Failed to send.
send-failed-too-large = Not sent: the message is too large.
send-failed-connection = The message was not sent. Check your connection or try again later.
send-failed-limit = Message limit reached
send-failed-links = Links cannot be sent until the invitation is accepted.
send-failed-threading = Threaded replies are not available in this chat yet.
send-pending = Sending...
send-retrying = Retrying...
send-retrying-network = Retrying... The message is delayed by connection problems. Check your network.
send-waiting = Waiting for an earlier action on this message to finish. It will be sent shortly.
send-retrying-throttled = Retrying... There are too many requests right now. Please wait a little.
send-service-unavailable = The service is temporarily unavailable. Sending will be retried automatically.

## Channel names

channel-name-start = A channel name cannot begin with an underscore (_) or a period (.)
channel-name-end = A channel name cannot end with a period (.)
channel-name-link = A channel name cannot contain a link

## Presence

presence-available = Available
presence-busy = Busy
presence-dnd = Do not disturb
presence-brb = Be right back
presence-appear-away = Appear away
presence-appear-offline = Appear offline
presence-away = Away
presence-offline = Offline

## Reactions

reaction-like = Like
reaction-heart = Heart
reaction-laugh = Laugh
reaction-surprised = Surprised
reaction-sad = Sad
reaction-angry = Angry

## Card labels read out by screen readers

card-title = Card title
card-subtitle = Card subtitle
card-text = Card text content
card-image = Image %1
card-button = Button %1
card-button-title = Button title
card-button-value = Button value
card-section = Section %1
card-section-title = Section title
card-section-text = Section text
card-activity-title = Activity title
card-activity-subtitle = Activity subtitle
card-activity-text = Activity text

## Tabs

tab-default-name = Page
tab-open-window = Open tab in new window
tab-expand = Expand tab
tab-reload = Reload tab
tab-open-browser = Open in browser
tab-copy-link = Copy link to tab
tab-rename = Rename
tab-settings = Settings
tab-permissions = App permissions
tab-about = About this tab
tab-move-left = Move left
tab-move-right = Move right
tab-remove = Remove
tab-name-required = Name is required
tab-name-duplicate = A tab with this name already exists. Choose another name.

## Durations: a part that is zero is left out

duration-call =
    { $hour ->
         [0] {""}
        *[other] { $hour }h
    } { $min ->
         [0] {""}
        *[other] { $min }m
    } { $sec ->
         [0] { $total ->
             [0] 0s
            *[other] {""}
            }
        *[other] { $sec }s
    }

duration-history-long =
    { $totalHour ->
         [0] {""}
        *[other] { $totalHour }h
    } { $min ->
         [0] {""}
        *[other] { $min }m
    }

duration-history-short =
    { $totalMin ->
         [0] {""}
        *[other] { $totalMin }m
    } { $sec ->
         [0] { $total ->
             [0] 0s
            *[other] {""}
            }
        *[other] { $sec }s
    }

duration-attendance =
    { $day ->
         [0] {""}
        *[other] { $day }d
    } { $hour ->
         [0] {""}
        *[other] { $hour }h
    } { $min ->
         [0] {""}
        *[other] { $min }m
    } { $sec ->
         [0] { $total ->
             [0] 0s
            *[other] {""}
            }
        *[other] { $sec }s
    }

duration-full =
    { $day ->
         [0] {""}
         [one] { $day } day
        *[other] { $day } days
    } { $hour ->
         [0] {""}
         [one] { $hour } hour
        *[other] { $hour } hours
    } { $min ->
         [0] {""}
         [one] { $min } minute
        *[other] { $min } minutes
    } { $sec ->
         [0] { $total ->
             [0] 0 seconds
            *[other] {""}
            }
         [one] { $sec } second
        *[other] { $sec } seconds
    }


media-image = Image
media-video = Video Clip
tab-name-too-long = Tab name cannot exceed 128 characters.
send-spam-detected = This message might not meet Teams standards. Edit it, and try again.
