pragma Singleton
import QtQuick

// Mock of the `Comfort` singleton from docs/gui-contract.md: the emoji used last, the mutes of this
// computer and the actions "mute for a time" and "mark as unread". `calls` records what the
// interface asked, for the tests.
QtObject {
    id: root

    property var recentEmoji: []
    readonly property string recentEmojiJson: JSON.stringify(recentEmoji)
    // [{key, account, conversation, title, accountName, untilMs (0: until turned off), service}]
    property var mutes: []
    readonly property string mutesJson: JSON.stringify(mutes)
    property var calls: []
    // `Date.now()` of the mock; a test can fix it.
    property double now: 0

    function init() {}
    function reset() { recentEmoji = []; mutes = []; calls = [] }
    function emojiUsed(emoji) {
        calls = calls.concat([["emojiUsed", emoji]])
        if (!emoji || emoji.length > 64)
            return
        recentEmoji = [emoji].concat(recentEmoji.filter(e => e !== emoji)).slice(0, 24)
    }
    function muteChat(account, conv, how) {
        calls = calls.concat([["muteChat", account, conv, how]])
        const span = { "1h": 1, "8h": 8, "1d": 24, "1w": 168 }[how]
        const key = account + "|" + conv
        const rest = mutes.filter(m => m.key !== key)
        if (how === "off")
            mutes = rest
        else
            mutes = rest.concat([{ key: key, account: account, conversation: conv, title: conv, accountName: account,
                                   untilMs: span ? (now || Date.now()) + span * 3600000 : 0, service: false }])
    }
    function clearMutes() {
        calls = calls.concat([["clearMutes"]])
        mutes = []
    }
    function markUnread(account, conv, unread) {
        calls = calls.concat([["markUnread", account, conv, unread]])
    }
    function markAllRead(account, area, space) {
        calls = calls.concat([["markAllRead", account, area, space]])
    }
}
