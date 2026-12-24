pragma Singleton
import QtQuick

// Mock of the `Messaging` singleton from docs/gui-contract.md: what the backends offer for
// messages, the files in flight, previews, the people found for a mention and the drafts.
// It changes the messages of the App mock the way the core would, so QML tests can follow
// a whole action. `calls` records what the interface asked for.
QtObject {
    id: root

    // What each account offers; a test can replace entries of `capsOverride`.
    property var capsOverride: ({})
    readonly property var capsObject: {
        App.stamp
        const out = {}
        for (const a of App.accounts) {
            const corp = a.backend === "corp"
            out[a.accountId] = Object.assign({
                replies: true, mentions: true, peopleSearch: true, edit: corp, delete: corp,
                reactions: a.capReactions !== false, attachments: true, voiceMessages: a.capVoice === true, verification: a.capVerification === true, maxAttachmentBytes: 25 * 1024 * 1024,
                richText: { bold: true, italic: true, underline: corp, strike: true, code: true, codeBlock: true, quote: true, lists: true, links: true, color: corp, headings: corp },
                reactionSet: corp ? ["\u{1F44D}", "❤️", "\u{1F606}", "\u{1F62E}", "\u{1F622}", "\u{1F620}"] : null
            }, capsOverride[a.accountId] || {})
        }
        return out
    }
    readonly property string capsJson: JSON.stringify(capsObject)
    property var transfers: []
    readonly property string transfersJson: JSON.stringify(transfers)
    property int thumbsRevision: 0
    property string peopleJson: "[]"
    property string peopleQuery: ""
    property string draftsStatus: "stored"
    property var drafts: ({})
    // Grows when `saveDraft` changes `drafts` in place; the list marks follow it.
    property int draftsRevision: 0
    readonly property string draftKeysJson: {
        draftsRevision
        const marks = {}
        for (const k of Object.keys(drafts))
            marks[k] = true
        return JSON.stringify(marks)
    }
    property var thumbs: ({})
    property var calls: []
    property int nextTransfer: 1
    // How many bytes a download moves per tick (a test sets it small to see progress).
    property var directory: [
        { id: "u1", name: "Demo Bravo", detail: "bravo@example.invalid" },
        { id: "u2", name: "Demo Brenda", detail: "brenda@example.invalid" },
        { id: "u3", name: "Demo Charlie", detail: "" }
    ]

    function log(call) { calls = calls.concat([call]) }

    // What the core answers for `formatPreview`: a rough stand-in, which finds the marks with
    // patterns and reports the kinds the account cannot show (the real work is `richsend.rs`).
    function formatPreview(accountId, text) {
        log("formatPreview " + accountId + " " + text)
        const caps = (capsObject[accountId] || {}).richText || {}
        const found = {
            bold: /\*\*[^*]+\*\*/, italic: /(^|[^*])\*[^*\s][^*]*\*/, underline: /<u>[^]*<\/u>/,
            strike: /~~[^~]+~~/, code: /`[^`]+`/, codeBlock: /```/, quote: /^> /m, lists: /^(- |\d+\. )/m,
            links: /\[[^\]]+\]\([^)]+\)/, color: /\{color:[a-z]+\}/, headings: /^#{1,3} /m
        }
        const names = { codeBlock: "code_block" }
        const lost = []
        for (const k of Object.keys(found))
            if (found[k].test(text) && caps[k] !== true)
                lost.push({ kind: names[k] || k, count: 1 })
        const esc = text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
        return JSON.stringify({ html: esc, plain: text, lost: lost, formatted: Object.keys(found).some(k => found[k].test(text)) })
    }
    function init() {}

    function sendMessage(accountId, convId, text, replyTo, pickedJson) {
        log("send " + convId + " reply=" + replyTo + " " + text)
        if (!App.shownConv(accountId, convId) || text.trim() === "")
            return
        const picked = JSON.parse(pickedJson || "[]")
        App.mutateMessages(accountId, convId, list => {
            const quoted = list.find(m => m.id === replyTo)
            list.push({ id: "n" + list.length + "x" + Date.now(), sender: App.accountOf(accountId).label, text: text.trim(),
                        sentAtMs: Date.now(), fromMe: true, pending: true, failed: false, externalUnlocked: false,
                        replyJson: quoted ? JSON.stringify({ id: quoted.id, sender: quoted.sender, preview: quoted.text }) : "",
                        mentionsJson: JSON.stringify(picked) })
            return list
        })
        App.settle.restart()
    }
    function change(accountId, convId, messageId, fn) {
        App.mutateMessages(accountId, convId, list => list.map(m => m.id === messageId ? fn(Object.assign({}, m)) : m))
    }
    function editMessage(accountId, convId, messageId, text, pickedJson) {
        log("edit " + messageId + " " + text)
        change(accountId, convId, messageId, m => {
            if (!m.fromMe)
                return m
            m.text = text.trim()
            m.html = undefined
            m.edited = true
            m.mentionsJson = pickedJson
            return m
        })
    }
    function deleteMessage(accountId, convId, messageId) {
        log("delete " + messageId)
        App.mutateMessages(accountId, convId, list => list.filter(m => m.id !== messageId || !m.fromMe))
    }
    function react(accountId, convId, messageId, emoji, add) {
        log("react " + messageId + " " + emoji + " " + add)
        change(accountId, convId, messageId, m => {
            const list = JSON.parse(m.reactionsJson || "[]")
            const r = list.find(x => x.emoji === emoji)
            if (add && !r)
                list.push({ emoji: emoji, count: 1, mine: true })
            else if (add && !r.mine) { r.count += 1; r.mine = true }
            else if (!add && r && r.mine) { r.count -= 1; r.mine = false }
            m.reactionsJson = JSON.stringify(list.filter(x => x.count > 0))
            return m
        })
    }
    function searchPeople(accountId, query) {
        log("people " + query)
        const q = query.trim()
        peopleQuery = q
        peopleJson = q === "" ? "[]" : JSON.stringify(directory.filter(p => p.name.toLowerCase().indexOf(q.toLowerCase()) >= 0))
    }
    function clearPeople() { peopleJson = "[]"; peopleQuery = "" }

    function begin(upload, accountId, convId, messageId, attachmentId, name, total) {
        const t = { id: nextTransfer++, direction: upload ? "up" : "down", accountId: accountId, convId: convId,
                    messageId: messageId, attachmentId: attachmentId, name: name, total: total, done: 0,
                    state: "running", error: "", path: "" }
        transfers = transfers.concat([t])
        return t.id
    }
    function update(id, props) {
        transfers = transfers.map(t => t.id === id ? Object.assign({}, t, props) : t)
    }
    // The mock finishes a transfer when a test calls `finish`, or after a while.
    function finish(id, state, error) {
        update(id, { state: state, done: state === "done" ? transfers.find(t => t.id === id).total : 0, error: error || "",
                     path: state === "done" ? "/tmp/saved/" + transfers.find(t => t.id === id).name : "" })
    }
    function sendFile(accountId, convId, path) {
        log("file " + path)
        const name = path.split("/").pop()
        const id = begin(true, accountId, convId, "", "", name, 1234)
        finishTimer.start()
        pendingUp = { id: id, accountId: accountId, convId: convId, name: name }
    }
    property var pendingUp: null
    property Timer finishTimer: Timer {
        interval: 150
        onTriggered: {
            const u = root.pendingUp
            if (!u)
                return
            root.pendingUp = null
            root.finish(u.id, "done")
            App.mutateMessages(u.accountId, u.convId, list => {
                list.push({ id: "f" + Date.now(), sender: App.accountOf(u.accountId).label, text: "", sentAtMs: Date.now(), fromMe: true,
                            pending: false, failed: false, externalUnlocked: false,
                            attachmentsJson: JSON.stringify([{ id: "up1", name: u.name, size: 1234, mime: "", kind: "other", thumb: false }]) })
                return list
            })
        }
    }
    function downloadAttachment(accountId, convId, messageId, attachmentId, target) {
        log("download " + attachmentId + " to " + target)
        begin(false, accountId, convId, messageId, attachmentId, "file-" + attachmentId, 1000)
    }
    function requestThumbnail(accountId, convId, messageId, attachmentId) {
        log("thumb " + attachmentId)
        const k = thumbnailKey(accountId, convId, messageId, attachmentId)
        if (!thumbs[k]) {
            thumbs[k] = true
            thumbsRevision++
        }
    }
    function thumbnailKey(accountId, convId, messageId, attachmentId) {
        return [accountId, convId, messageId, attachmentId].join("|")
    }
    function thumbnailUrl(key, revision) {
        // One transparent pixel as PNG.
        return thumbs[key] ? "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==" : ""
    }
    function cancelTransfer(id) { update(id, { state: "cancelled" }) }
    function dismissTransfer(id) { transfers = transfers.filter(t => t.id !== id) }
    function saveDraft(accountId, convId, text, pickedJson, replyTo) {
        const k = accountId + "|" + convId
        // Like the core: a quote alone is a draft too.
        if (text.trim() === "" && !replyTo && JSON.parse(pickedJson || "[]").length === 0)
            delete drafts[k]
        else
            drafts[k] = { text: text, picked: JSON.parse(pickedJson || "[]"), replyTo: replyTo }
        draftsRevision++
    }
    function draftOf(accountId, convId) {
        const d = drafts[accountId + "|" + convId]
        return d ? JSON.stringify(d) : ""
    }
    function textForEdit(accountId, convId, messageId) {
        const m = (App.history[accountId + "|" + convId] || []).find(x => x.id === messageId && x.fromMe && !x.pending && !x.failed)
        return m ? JSON.stringify({ text: m.text, picked: JSON.parse(m.mentionsJson || "[]") }) : ""
    }
    function flushDrafts() { log("flush") }
}
