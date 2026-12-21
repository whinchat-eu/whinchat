pragma Singleton
import QtQuick

// Mock of the `Contacts` singleton from docs/gui-contract.md: the unified contacts of all
// accounts. `entries` are invented; merging, unmerging, keeping and dismissing work on them like
// the core does (merging only on a call, never by itself). `calls` records what the interface
// asked for.
QtObject {
    id: root

    property bool active: false
    property string status: "stored"
    property var calls: []
    property var dismissedPairs: []
    // [{ id, name, notes, avatar, saved, idents: [{account, person, name, ...}] }]
    property var entries: [
        { id: "i:corp:alpha|u1", name: "Alex Example", notes: "", avatar: "", saved: false, idents: [
            { account: "corp:alpha", person: "u1", name: "Alex Example", accountLabel: "Alpha", accountColor: "#2d6cdf", accountAbbr: "AL", detail: "alex@example.invalid", live: true, convs: [{ id: "c1", title: "Alex Example" }] } ] },
        { id: "i:matrix:beta|@alex:example.invalid", name: "alex example", notes: "", avatar: "", saved: false, idents: [
            { account: "matrix:beta", person: "@alex:example.invalid", name: "alex example", accountLabel: "Beta", accountColor: "#1f9d6b", accountAbbr: "BE", detail: "", live: true, convs: [] } ] },
        { id: "i:corp:alpha|u2", name: "Robin Sample", notes: "", avatar: "", saved: false, idents: [
            { account: "corp:alpha", person: "u2", name: "Robin Sample", accountLabel: "Alpha", accountColor: "#2d6cdf", accountAbbr: "AL", detail: "", live: true, convs: [] } ] }
    ]
    property var suggestionList: [{ a: "i:corp:alpha|u1", b: "i:matrix:beta|@alex:example.invalid", why: "same-name" }]
    readonly property string json: JSON.stringify({
        status: status,
        dismissed: dismissedPairs.length,
        entries: entries,
        suggestions: suggestionList
    })

    function note(name, args) {
        const c = calls.slice()
        c.push({ name: name, args: args })
        calls = c
    }
    function init() {}
    function activate(on) { active = on; note("activate", [on]) }
    function indexOfId(id) { return entries.findIndex(e => e.id === id) }
    function merge(a, b) {
        note("merge", [a, b])
        const i = indexOfId(a), j = indexOfId(b)
        if (i < 0 || j < 0 || i === j)
            return
        const list = entries.slice()
        const first = list[i]
        const merged = Object.assign({}, first, { id: "c:1", saved: true, merged: true, idents: first.idents.concat(list[j].idents) })
        const out = list.filter((_, k) => k !== i && k !== j)
        out.unshift(merged)
        entries = out
        suggestionList = suggestionList.filter(s => !(s.a === a && s.b === b))
    }
    function unmerge(id, part) {
        note("unmerge", [id, part])
        const i = indexOfId(id)
        if (i < 0)
            return
        const list = entries.slice()
        const e = list[i]
        const ident = e.idents[part]
        const rest = Object.assign({}, e, { idents: e.idents.filter((_, k) => k !== part) })
        const alone = { id: "i:" + ident.account + "|" + ident.person, name: ident.name, notes: "", avatar: "", saved: false, idents: [ident] }
        if (rest.idents.length === 1)
            list.splice(i, 1, Object.assign(rest, { merged: false }), alone)
        else
            list.splice(i, 1, rest, alone)
        entries = list
    }
    function splitAll(id) { note("splitAll", [id]) }
    function keep(id) {
        note("keep", [id])
        entries = entries.map(e => e.id === id ? Object.assign({}, e, { saved: true }) : e)
    }
    function rename(id, name) {
        note("rename", [id, name])
        entries = entries.map(e => e.id === id ? Object.assign({}, e, { name: name, saved: true }) : e)
    }
    function setNotes(id, text) {
        note("setNotes", [id, text])
        entries = entries.map(e => e.id === id ? Object.assign({}, e, { notes: text, saved: true }) : e)
    }
    function setAvatar(id, avatar) {
        note("setAvatar", [id, avatar])
        entries = entries.map(e => e.id === id ? Object.assign({}, e, { avatar: avatar, saved: true }) : e)
    }
    function dismiss(a, b) {
        note("dismiss", [a, b])
        dismissedPairs = dismissedPairs.concat([[a, b]])
        suggestionList = suggestionList.filter(s => !(s.a === a && s.b === b))
    }
    function clearDismissed() { note("clearDismissed", []); dismissedPairs = [] }
    function find(query) {
        const q = String(query).trim().toLowerCase()
        return JSON.stringify(q === "" ? [] : entries.filter(e => e.name.toLowerCase().indexOf(q) >= 0))
    }
    function card(accountId, name, senderId) {
        const q = String(name).toLowerCase()
        const e = entries.find(x => x.idents.some(i => i.account === accountId && (i.person === senderId || i.name.toLowerCase() === q)))
        return e ? JSON.stringify(e) : ""
    }
}
