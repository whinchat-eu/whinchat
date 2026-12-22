import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// Test hook of `--ui-report` (docs/gui-contract.md): writes what the real window shows, as one JSON
// line on standard error, and quits. Names of visible items (`objectName`), the popups that are
// open, the shortcuts that are enabled, `modalOpen`, and the state of the bridges. The Rust test
// `tests/real_main.rs` reads it. Inactive in normal runs (ScreenshotHook starts it).
Item {
    id: report

    required property var window
    // The overlay of the window: popups of the main window put their content there.
    property Item overlay: null
    property var out: ({})
    property var steps: []

    // Every object below `root`: the visual children and the declared ones (popups, shortcuts).
    function eachObject(root, fn) {
        const seen = new Set()
        const todo = [root]
        while (todo.length > 0) {
            const o = todo.pop()
            if (o === null || o === undefined || seen.has(o))
                continue
            seen.add(o)
            fn(o)
            for (const key of ["data", "children", "contentData", "contentChildren"]) {
                const list = o[key]
                if (list)
                    for (let i = 0; i < list.length; i++)
                        todo.push(list[i])
            }
            if (o.contentItem)
                todo.push(o.contentItem)
        }
    }
    function isPopup(o) {
        return typeof o.opened === "boolean" && o.closePolicy !== undefined && typeof o.close === "function"
    }
    function isShortcut(o) {
        return o.sequences !== undefined && o.context !== undefined && o.nativeText !== undefined
    }
    // What `win` shows now.
    function snapshot(win) {
        const names = {}
        const popups = []
        const shortcuts = []
        const roots = [win]
        if (win === report.window && report.overlay)
            roots.push(report.overlay)
        for (const r of roots) {
            eachObject(r, o => {
                if (o.objectName && o.visible === true && o.width > 0 && o.height > 0)
                    names[o.objectName] = (names[o.objectName] || 0) + 1
                if (isPopup(o) && o.visible) {
                    popups.push({ name: o.objectName || String(o).split("(")[0], modal: o.modal === true,
                        escapes: (o.closePolicy & Popup.CloseOnEscape) !== 0 })
                }
                // A submenu of an open menu has no item of its own to name: its name counts.
                if (isPopup(o) && typeof o.menuAt === "function" && o.visible === true && typeof o.count === "number") {
                    for (let i = 0; i < o.count; i++) {
                        const it = o.itemAt(i)
                        if (it && it.visible && it.subMenu && it.subMenu.objectName)
                            names[it.subMenu.objectName] = (names[it.subMenu.objectName] || 0) + 1
                    }
                }
                if (isShortcut(o) && o.enabled)
                    shortcuts.push(o.sequence !== undefined && String(o.sequence) !== "" ? String(o.sequence) : Array.from(o.sequences).map(String).join("|"))
            })
        }
        return { names: names, popups: popups, shortcuts: shortcuts, modalOpen: win.modalOpen === true }
    }
    function messageViewOf(win) {
        return win === report.window ? win.pane0 : win.messages
    }
    // The first bubble that offers a thread and a pin, or the first one.
    function menuBubble(view) {
        const list = view.messageList
        let first = null
        for (let i = list.count - 1; i >= 0; i--) {
            const b = list.itemAtIndex(i)
            if (!b)
                continue
            first = first || b
            if (b.canThread || b.canPin)
                return b
        }
        return first
    }
    // The names that a menu adds to the ones already shown.
    function added(win, base) {
        const now = snapshot(win).names
        return Object.keys(now).filter(n => !(n in base))
    }

    function run(withMenus) {
        const state = {
            chat: App.currentKey,
            level: App.currentLevel,
            account: App.currentAccountId,
            mentionsCount: Convo.mentionsCount,
            caps: (Util.parseObject(Messaging.capsJson) || {})[App.currentAccountId] || ({}),
            pinned: ((Util.parseObject(Convo.pinnedJson) || {})[App.currentAccountId + "|" + App.currentConvId] || []).length,
            thread: Util.parseObject(Convo.threadJson) !== null
        }
        out = { main: snapshot(window), state: state, menus: {}, chatWindows: [] }
        const base = out.main.names
        const queue = []
        const view = window.pane0
        // The menus are looked at only without a dialog (a modal one covers the window).
        if (withMenus) {
            queue.push(() => {
                const b = menuBubble(view)
                if (b)
                    view.openMenu(b, 20, 10)
            })
            queue.push(() => {
                out.menus.message = added(window, base)
                view.actionMenu.close()
            })
            queue.push(() => window.sidebarItem.conversationList.openMenuOfRow(0))
            queue.push(() => {
                out.menus.conversation = added(window, base)
                window.sidebarItem.conversationList.contextMenu.close()
            })
        }
        for (let i = 0; i < 8; i++) {
            const w = window.chatWindowAt(i)
            if (!w)
                break
            const entry = { snapshot: snapshot(w), menu: [] }
            out.chatWindows.push(entry)
            queue.push(() => {
                const v = messageViewOf(w)
                const b = menuBubble(v)
                if (b)
                    v.openMenu(b, 20, 10)
            })
            queue.push(() => {
                entry.menu = added(w, entry.snapshot.names)
                messageViewOf(w).actionMenu.close()
            })
        }
        steps = queue
        tick.start()
    }
    Timer {
        id: tick
        interval: 400
        repeat: true
        onTriggered: {
            const next = report.steps.shift()
            if (next) {
                next()
                return
            }
            tick.stop()
            console.warn("WHINCHAT-UI-REPORT " + JSON.stringify(report.out))
            Qt.quit()
        }
    }
}
