import QtQuick
import eu.whinchat.app
import "WindowGeometry.js" as Geo

// The chat windows of their own (docs/windows.md): one ChatWindow per id of Windows.idsJson,
// kept in step without rebuilding the ones that stay. The main window owns one of these.
Item {
    id: root
    visible: false
    // The main window, for Ctrl+Tab.
    property var host: null
    signal contactRequested(string accountId, string name)
    signal verifyRequested(string accountId, string personId)
    // Ctrl+Shift+N in a chat window: the main window takes the chat back.
    signal reattachRequested(string accountId, string convId)
    signal mainRequested

    readonly property int count: rows.count
    readonly property alias instances: chats

    ListModel { id: rows }
    Connections {
        target: Windows
        function onIdsJsonChanged() { root.sync() }
    }
    Component.onCompleted: sync()

    // The windows follow the ids the core holds.
    function sync() {
        const ids = Util.parse(Windows.idsJson)
        for (let i = rows.count - 1; i >= 0; i--) {
            if (ids.indexOf(rows.get(i).winId) < 0)
                rows.remove(i)
        }
        const have = []
        for (let k = 0; k < rows.count; k++)
            have.push(rows.get(k).winId)
        ids.filter(id => have.indexOf(id) < 0).forEach(id => rows.append({ winId: id }))
    }
    // The entry of Windows.stateJson of a chat that is in a window of its own, or null.
    function windowOf(accountId, convId) {
        const s = Util.parseObject(Windows.stateJson)
        return s && s.windows ? (s.windows.find(w => w.accountId === accountId && w.convId === convId) || null) : null
    }
    // The windows that are shown, the main window first.
    function shown() {
        const all = []
        if (host && host.visible)
            all.push(host)
        for (let i = 0; i < chats.count; i++) {
            const w = chats.objectAt(i)
            if (w && w.visible)
                all.push(w)
        }
        return all
    }
    // Ctrl+Tab and Ctrl+Shift+Tab: the next window of the app comes to the front.
    function cycle(delta) {
        const all = shown()
        const to = all[Geo.nextIndex(all.length, all.findIndex(w => w.active), delta)]
        if (!to)
            return
        if (to === host)
            root.mainRequested()
        else
            to.raiseWindow()
    }

    Instantiator {
        id: chats
        model: rows
        delegate: ChatWindow {
            onCycleRequested: delta => root.cycle(delta)
            onContactRequested: (accountId, name) => { root.mainRequested(); root.contactRequested(accountId, name) }
            onVerifyRequested: (accountId, personId) => { root.mainRequested(); root.verifyRequested(accountId, personId) }
            onReattachRequested: (accountId, convId) => { Windows.close(winId); root.reattachRequested(accountId, convId) }
        }
    }
}
