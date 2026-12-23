pragma Singleton
import QtQuick

// Mock of the `Quick` singleton from docs/gui-contract.md: reply later, bookmarks, text snippets
// and the command palette, all in memory. The behaviour follows the core where the interface
// depends on it (marks are one per conversation, a bookmark of the same message is changed instead
// of doubled, a copy is kept only when asked for, names of snippets are unique, a command is only
// listed while it is available). `calls` records what the interface asked for; a test sets
// `commandList` (the commands `commands()` filters by title) and reads `ran`.
QtObject {
    id: root

    property string status: "stored"
    property int stamp: 1
    property var later: []
    property var bookmarkList: []
    property var snippetList: []
    property var calls: []
    property var ran: []
    property string uiActionJson: ""
    property string resultJson: ""
    property var commandList: []
    property int seq: 0

    readonly property int revision: stamp
    readonly property string laterJson: { stamp; return JSON.stringify(later.map(rowOf)) }
    readonly property string marksJson: {
        stamp
        const o = {}
        for (const l of later)
            o[l.accountId + "|" + l.convId] = l.dueMs > 0 && l.dueMs <= Date.now() ? "due" : "set"
        return JSON.stringify(o)
    }
    readonly property int dueCount: { stamp; return later.filter(l => l.dueMs > 0 && l.dueMs <= Date.now()).length }
    readonly property string snippetsJson: { stamp; return JSON.stringify(snippetList.slice().sort((a, b) => a.name.localeCompare(b.name))) }
    readonly property string tagsJson: {
        stamp
        const t = Array.from(new Set(bookmarkList.filter(b => b.tag !== "").map(b => b.tag)))
        t.sort()
        return JSON.stringify(t)
    }
    readonly property int bookmarkCount: { stamp; return bookmarkList.length }

    function log(call) { calls = calls.concat([call]) }
    function touch() { stamp += 1 }
    function init() {}
    function conv(a, c) { return App.conversationOf ? App.conversationOf(a, c) : null }
    function rowOf(l) {
        const acc = App.accountOf ? App.accountOf(l.accountId) : null
        return { key: l.accountId + "|" + l.convId, accountId: l.accountId, convId: l.convId, message: l.message,
                 title: l.title, accountName: acc ? acc.label : "", accountColor: acc ? acc.color : "", accountAbbr: acc ? acc.abbr : "",
                 dueMs: l.dueMs, due: l.dueMs > 0 && l.dueMs <= Date.now(), createdMs: l.createdMs }
    }

    function whenMs(when, atMs) {
        const now = Date.now()
        switch (when) {
        case "none": return 0
        case "10m": return now + 600000
        case "1h": return now + 3600000
        case "3h": return now + 3 * 3600000
        case "evening": { const d = new Date(now); d.setHours(18, 0, 0, 0); if (d.getTime() <= now) d.setDate(d.getDate() + 1); return d.getTime() }
        case "tomorrow": { const d = new Date(now); d.setDate(d.getDate() + 1); d.setHours(8, 0, 0, 0); return d.getTime() }
        case "custom": return atMs
        }
        return -1
    }
    function laterSet(account, convId, message, when, atMs) {
        log({ op: "laterSet", account: account, conv: convId, message: message, when: when, atMs: atMs })
        const due = whenMs(when, atMs)
        if (due < 0 || (due !== 0 && due < Date.now() - 60000))
            return
        const old = later.find(l => l.accountId === account && l.convId === convId)
        const row = { accountId: account, convId: convId, message: message, title: "Chat " + convId, dueMs: due,
                      createdMs: old ? old.createdMs : Date.now() }
        later = later.filter(l => l !== old).concat([row])
        touch()
    }
    function laterSnooze(account, convId, when, atMs) {
        log({ op: "laterSnooze", account: account, conv: convId, when: when, atMs: atMs })
        const due = whenMs(when, atMs)
        const l = later.find(x => x.accountId === account && x.convId === convId)
        if (!l || due <= 0)
            return
        l.dueMs = due
        later = later.slice()
        touch()
    }
    function laterDone(account, convId) {
        log({ op: "laterDone", account: account, conv: convId })
        later = later.filter(l => !(l.accountId === account && l.convId === convId))
        touch()
    }
    function laterOf(account, convId) {
        stamp
        const l = later.find(x => x.accountId === account && x.convId === convId)
        return l ? JSON.stringify(rowOf(l)) : ""
    }

    function bookmarkSave(account, convId, message, note, tag, keepCopy, text, sender, sentMs) {
        log({ op: "bookmarkSave", account: account, conv: convId, message: message, note: note, tag: tag, keepCopy: keepCopy, text: text, sender: sender, sentMs: sentMs })
        const old = bookmarkList.find(b => b.accountId === account && b.convId === convId && b.message === message)
        const row = { id: old ? old.id : "b" + (++seq), accountId: account, convId: convId, message: message,
                      title: "Chat " + convId, note: note, tag: tag.trim(), copy: keepCopy ? text.slice(0, 280) : null,
                      sender: keepCopy ? sender : null, sentMs: sentMs, createdMs: old ? old.createdMs : Date.now() + seq }
        bookmarkList = bookmarkList.filter(b => b !== old).concat([row])
        touch()
    }
    function bookmarkUpdate(id, note, tag) {
        log({ op: "bookmarkUpdate", id: id, note: note, tag: tag })
        const b = bookmarkList.find(x => x.id === id)
        if (b) {
            b.note = note
            b.tag = tag.trim()
            bookmarkList = bookmarkList.slice()
            touch()
        }
    }
    function bookmarkDropCopy(id) {
        log({ op: "bookmarkDropCopy", id: id })
        const b = bookmarkList.find(x => x.id === id)
        if (b) {
            b.copy = null
            b.sender = null
            bookmarkList = bookmarkList.slice()
            touch()
        }
    }
    function bookmarkRemove(id) {
        log({ op: "bookmarkRemove", id: id })
        bookmarkList = bookmarkList.filter(b => b.id !== id)
        touch()
    }
    function decorate(b) {
        const acc = App.accountOf ? App.accountOf(b.accountId) : null
        return Object.assign({ accountName: acc ? acc.label : "", accountColor: acc ? acc.color : "", accountAbbr: acc ? acc.abbr : "" }, b)
    }
    function bookmarks(query, tag, account) {
        stamp
        const words = query.toLowerCase().split(/\s+/).filter(w => w !== "")
        const out = bookmarkList.filter(b => (tag === "" || b.tag === tag) && (account === "" || b.accountId === account)
            && words.every(w => (b.note + "\n" + b.tag + "\n" + b.title + "\n" + (b.copy || "")).toLowerCase().indexOf(w) >= 0))
        out.sort((a, b) => b.createdMs - a.createdMs)
        return JSON.stringify(out.map(decorate))
    }
    function bookmarkOf(account, convId, message) {
        stamp
        const b = bookmarkList.find(x => x.accountId === account && x.convId === convId && x.message === message)
        return b ? JSON.stringify(decorate(b)) : ""
    }

    function snippetSave(id, name, abbr, text) {
        log({ op: "snippetSave", id: id, name: name, abbr: abbr, text: text })
        const n = name.trim()
        const a = abbr.trim().replace(/^\/+/, "")
        const key = n === "" ? "quick-error-snippet-name"
            : /\s/.test(a) || a.length > 16 ? "quick-error-snippet-abbr-bad"
            : a !== "" && snippetList.some(s => s.id !== id && (s.abbr || "").toLowerCase() === a.toLowerCase()) ? "quick-error-abbr-taken"
            : text.trim() === "" ? "quick-error-snippet-empty"
            : snippetList.some(s => s.id !== id && s.name.toLowerCase() === n.toLowerCase()) ? "quick-error-duplicate" : ""
        if (key !== "") {
            resultJson = JSON.stringify({ n: ++seq, kind: "error", key: key })
            return
        }
        const old = snippetList.find(s => s.id === id)
        snippetList = snippetList.filter(s => s !== old).concat([{ id: old ? id : "s" + (++seq), name: n, abbr: a, text: text }])
        touch()
    }
    function snippetRemove(id) {
        log({ op: "snippetRemove", id: id })
        snippetList = snippetList.filter(s => s.id !== id)
        touch()
    }
    function snippetImport(path) { log({ op: "snippetImport", path: path }) }
    function snippetExport(path) { log({ op: "snippetExport", path: path }) }
    function expand(id, account, convId) {
        const s = snippetList.find(x => x.id === id)
        if (!s)
            return ""
        return s.text.replace(/\{date\}/g, "2026-12-21").replace(/\{time\}/g, "09:05").replace(/\{name\}/g, "Name of " + convId).replace(/\{me\}/g, "Me")
    }

    function commands(query, limit) {
        const q = query.toLowerCase().replace(/\s+/g, "")
        // (a subsequence match: impl/ cannot import the module's own `Util`)
        const inOrder = title => { let i = 0; for (const ch of title.toLowerCase()) if (ch === q[i]) i++; return i >= q.length }
        const hits = commandList.filter(c => q === "" || inOrder(c.title))
        return JSON.stringify(hits.slice(0, limit))
    }
    function runCommand(id) {
        ran = ran.concat([id])
        log({ op: "runCommand", id: id })
    }
    function dismissResult() { resultJson = "" }
}
