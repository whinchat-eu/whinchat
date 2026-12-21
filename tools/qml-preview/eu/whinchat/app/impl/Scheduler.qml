pragma Singleton
import QtQuick

// Mock of the `Scheduler` singleton from docs/gui-contract.md: the scheduled messages and the
// questions about missed times. It keeps the items in memory and mimics the core's answers;
// `calls` records what the interface asked for. A test sets `addError` (the key the next add
// fails with), `status`, or fills `items` and calls `touch()`.
QtObject {
    id: root

    property string status: "stored"
    property string resultJson: ""
    property string addError: ""
    property var items: []
    property var calls: []
    property int stamp: 0
    // The zone of the mock: minutes east of UTC, and the moment from which the summer time
    // offset applies (a test moves them to check what the dialog shows).
    property double gapStart: 0

    readonly property string itemsJson: { stamp; return JSON.stringify(items.map(view)) }
    readonly property string missedJson: {
        stamp
        return JSON.stringify(items.map(view).filter(i => i.phase === "missed" || i.phase === "uncertain"))
    }
    readonly property string byConvJson: {
        stamp
        const m = {}
        for (const i of items) {
            const k = i.account + "|" + i.conversation
            const e = m[k] || { count: 0, nextMs: i.dueMs }
            e.count += 1
            e.nextMs = Math.min(e.nextMs, i.dueMs)
            m[k] = e
        }
        return JSON.stringify(m)
    }

    function log(call) { calls = calls.concat([call]) }
    function init() {}
    function touch() { stamp += 1 }
    function view(i) {
        const now = Date.now()
        let phase = i.phase || "waiting"
        if (phase === "waiting" && now - i.dueMs > 300000)
            phase = "missed"
        else if (phase === "waiting" && i.dueMs <= now)
            phase = "due"
        return Object.assign({ accountLabel: "Alpha", accountColor: "#3b6ea5", reason: "", progress: 0, parts: 1, replyTo: "", files: [],
                               editable: phase === "waiting" || phase === "due" || phase === "failed" || phase === "cannot" }, i, { phase: phase })
    }
    function find(id) { return items.findIndex(i => i.id === id) }
    function remove(id) {
        items = items.filter(i => i.id !== id)
        touch()
    }

    function add(token, account, conv, text, pickedJson, replyTo, filesJson, dueMs) {
        log(["add", token, account, conv, text, pickedJson, replyTo, filesJson, dueMs])
        if (addError !== "") {
            resultJson = JSON.stringify({ token: token, ok: false, error: addError })
            return
        }
        const id = String(items.length + 1).padStart(32, "0")
        const files = JSON.parse(filesJson).map(f => ({ name: String(f).split("/").pop(), size: 10 }))
        items = items.concat([{ id: id, account: account, conversation: conv, title: "Demo Bravo", text: text, dueMs: dueMs,
                                createdMs: Date.now(), files: files, parts: files.length + (text.trim() === "" ? 0 : 1) }])
        resultJson = JSON.stringify({ token: token, ok: true, id: id })
        touch()
    }
    function setTime(id, ms) {
        log(["setTime", id, ms])
        const at = find(id)
        if (at >= 0) { items[at].dueMs = ms; items[at].phase = "waiting"; touch() }
    }
    function setText(id, text) {
        log(["setText", id, text])
        const at = find(id)
        if (at >= 0) { items[at].text = text; touch() }
    }
    function sendNow(id) {
        log(["sendNow", id])
        remove(id)
    }
    function cancel(id) {
        log(["cancel", id])
        remove(id)
    }
    function resolve(id, choice, ms) {
        log(["resolve", id, choice, ms])
        if (choice === "reschedule") {
            const at = find(id)
            if (at >= 0) { items[at].dueMs = ms; items[at].phase = "waiting"; touch() }
        } else {
            remove(id)
        }
    }
    function clearResult() {
        log(["clearResult"])
        resultJson = ""
    }
    function presets() {
        const now = Date.now()
        return JSON.stringify([
            { id: "in-30m", ms: now + 30 * 60000 },
            { id: "in-1h", ms: now + 60 * 60000 },
            { id: "in-3h", ms: now + 180 * 60000 },
            { id: "tomorrow", ms: now + 24 * 3600000 },
            { id: "monday", ms: now + 3 * 24 * 3600000 }])
    }
    // The zone of the machine the test runs on; a time inside `gapStart` .. +1 h moves ahead.
    function resolveLocal(y, mo, d, h, mi) {
        const ms = new Date(y, mo - 1, d, h, mi).getTime()
        const shifted = gapStart > 0 && ms >= gapStart && ms < gapStart + 3600000
        return JSON.stringify({ ok: true, ms: shifted ? ms + 3600000 : ms, shifted: shifted, ambiguous: false })
    }
}
