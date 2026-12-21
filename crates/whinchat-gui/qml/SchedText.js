.pragma library

// Words and colours of scheduled messages (SendLaterDialog.qml, ScheduledList.qml,
// MissedScheduledDialog.qml): pure functions, tested in tst_sched.qml.

// The exact local time of a moment, in the zone of this computer: "Mon 2026-12-21 18:00".
function whenText(ms, lang) {
    const d = new Date(ms)
    if (isNaN(d.getTime()))
        return ""
    return d.toLocaleString(Qt.locale(lang || "en"), "ddd yyyy-MM-dd HH:mm")
}

// "ok" for what is as planned, "warn" for what needs a decision, "danger" for what did not work.
function tone(phase) {
    if (phase === "missed" || phase === "uncertain")
        return "warn"
    if (phase === "failed" || phase === "cannot")
        return "danger"
    return "ok"
}

// Whether the item may be changed (time, text) or deleted at this moment.
function editable(item) {
    return item.editable === true
}

// The items of a conversation key "<account>|<conversation>".
function forConversation(items, account, conv) {
    return items.filter(i => i.account === account && i.conversation === conv)
}

// The names of the files of an item, at most `max`, with a count of the rest: "a.pdf, b.png and 2 more".
function fileNames(files, max) {
    const names = files.map(f => f.name)
    return { shown: names.slice(0, max), more: Math.max(0, names.length - max) }
}
