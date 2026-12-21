pragma Singleton
import QtQuick

// Mock of the `Windows` singleton of docs/gui-contract.md: the chats in windows of their own.
// `calls` records what the interface asked for; `list` holds the windows, as the core would.
QtObject {
    id: root

    property var calls: []
    property var list: []
    property int max: 8
    property bool restore: true
    property var raise: ({ id: 0, n: 0 })
    property int focused: 0
    property int nextId: 1
    readonly property string stateJson: JSON.stringify({ max: max, restore: restore, windows: list, raise: raise, focused: focused })
    readonly property string idsJson: JSON.stringify(list.map(w => w.id))

    function note(name, args) {
        const c = calls.slice()
        c.push({ name: name, args: args })
        calls = c
    }
    function reset() {
        calls = []
        list = []
        raise = { id: 0, n: 0 }
        focused = 0
        nextId = 1
        restore = true
    }
    function init() {}
    function open(accountId, convId) {
        note("open", [accountId, convId])
        const have = list.find(w => w.accountId === accountId && w.convId === convId)
        if (have) {
            raise = { id: have.id, n: raise.n + 1 }
            return
        }
        if (list.length >= max)
            return
        const l = list.slice()
        l.push({ id: nextId, key: accountId + "|" + convId, accountId: accountId, convId: convId, title: "Chat " + nextId,
                 accountName: "Work", accountColor: "#3a6593", accountAbbr: "W", accountState: "connected", level: "encrypted",
                 capLinkPreviews: false, processState: "", processText: "", hasOlder: false, loadingOlder: false, geometry: null })
        nextId++
        list = l
    }
    function close(id) {
        note("close", [id])
        list = list.filter(w => w.id !== id)
        if (focused === id)
            focused = 0
    }
    function setWindowFocus(id, on) {
        note("setWindowFocus", [id, on])
        if (on)
            focused = id
        else if (focused === id)
            focused = 0
    }
    function setGeometry(id, x, y, w, h) {
        note("setGeometry", [id, x, y, w, h])
        list = list.map(e => e.id === id ? Object.assign({}, e, { geometry: { x: x, y: y, w: w, h: h } }) : e)
    }
    function beginQuit() { note("beginQuit", []) }
}
