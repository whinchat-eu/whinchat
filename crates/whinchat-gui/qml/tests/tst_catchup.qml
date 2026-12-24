import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Catching up (docs/comfort.md): the line "New" above the first unread message, the jump to it
// (button, Shift+Page Up), and the entries "mark all as read" of the conversation menu, the area
// rail and the space bar. They only ask: the window confirms first (tst_main_modal.qml).
Item {
    id: scene
    width: 900; height: 600
    MessageView { id: mv; x: 0; y: 0; width: 500; height: 400 }
    Rail { id: rail; x: 500; width: 120; height: 600 }
    ConversationList { id: cl; x: 620; width: 280; height: 300 }
    SpaceBar { id: bar; x: 620; y: 320; width: 280 }
    // As in Main.qml and ChatWindow.qml.
    Shortcut { sequence: "Shift+PgUp"; onActivated: mv.jumpToNew() }
    SignalSpy { id: listAsk; target: cl; signalName: "markAllReadRequested" }
    SignalSpy { id: railAsk; target: rail; signalName: "markAllReadRequested" }
    SignalSpy { id: spaceAsk; target: bar; signalName: "markAllReadRequested" }

    TestCase {
        name: "Catchup"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Comfort.reset()
            listAsk.clear(); railAsk.clear(); spaceAsk.clear()
        }
        function msgs(n, firstNew) {
            const l = []
            for (let i = 0; i < n; i++)
                l.push({ id: "m" + i, sender: "Demo Bravo", text: "hello " + i, sentAtMs: Date.now() - (n - i) * 1000,
                         fromMe: false, pending: false, failed: false, externalUnlocked: false, firstNew: i === firstNew })
            return l
        }
        function findList(item) {
            for (let i = 0; i < item.children.length; i++) {
                const c = item.children[i]
                if (c instanceof ListView) return c
                const r = findList(c)
                if (r) return r
            }
            return null
        }
        function open(n, firstNew) {
            App.olderLeft = 0
            App.setMessages([])
            App.currentAccountId = "corp:alpha"
            App.currentConvId = "c1"
            App.currentKey = "corp:alpha|c1"
            wait(50)
            App.setMessages(msgs(n, firstNew))
            wait(200)
            return findList(mv)
        }
        function firstShown(list) {
            return list.indexAt(list.width / 2, list.contentY + list.topMargin + 1)
        }

        function test_the_line_shows_above_the_first_unread_message_and_is_announced() {
            const list = open(5, 2)
            const b = list.itemAtIndex(2)
            verify(b)
            verify(b.firstNew)
            const line = findChild(b, "newDivider")
            verify(line && line.visible)
            compare(line.label, "New")
            verify(b.Accessible.name.indexOf("New, ") === 0, b.Accessible.name)
            verify(!findChild(list.itemAtIndex(1), "newDivider").visible)
            compare(mv.newRow, 2)
        }
        function test_the_button_and_shift_page_up_jump_to_the_line() {
            const list = open(80, 20)
            tryVerify(() => list.atYEnd)
            const button = findChild(mv, "jumpNewButton")
            tryVerify(() => button.visible, 2000, "the line is above the shown part")
            mouseClick(button)
            tryVerify(() => Math.abs(firstShown(list) - 20) <= 1, 2000, "at " + firstShown(list))
            verify(!list.follow)
            tryVerify(() => !button.visible)
            // Back to the end, then the key in the message list.
            list.forceActiveFocus()
            keyClick(Qt.Key_End)
            tryVerify(() => list.atYEnd)
            keyClick(Qt.Key_PageUp, Qt.ShiftModifier)
            tryVerify(() => Math.abs(firstShown(list) - 20) <= 1, 2000, "at " + firstShown(list))
            // The window's shortcut works while the composer has the focus.
            keyClick(Qt.Key_End)
            tryVerify(() => list.atYEnd)
            mv.focusInput()
            tryVerify(() => mv.composerItem.input.activeFocus)
            keyClick(Qt.Key_PageUp, Qt.ShiftModifier)
            tryVerify(() => Math.abs(firstShown(list) - 20) <= 1, 2000, "from the composer at " + firstShown(list))
            // Without a line Shift+Page Up only scrolls a page.
            App.setMessages(msgs(80, -1))
            wait(100)
            compare(mv.newRow, -1)
            verify(!mv.jumpToNew())
            verify(!button.visible)
        }
        function test_a_line_on_the_first_row_loads_older_messages() {
            const list = open(60, 0)
            App.olderLeft = 12
            wait(50)
            verify(mv.hasOlder)
            verify(mv.jumpToNew())
            verify(mv.seekNew, "the first unread message is not loaded yet")
            tryCompare(App, "olderLeft", 0)
            // Another conversation ends the search.
            App.currentKey = "corp:alpha|c2"
            wait(50)
            verify(!mv.seekNew)
        }
        function test_the_conversation_menu_asks_for_all_of_the_account() {
            App.setConversations([{ key: "a1|c0", accountId: "a1", convId: "c0", title: "Conv 0", kind: "direct",
                                    preview: "p", lastActivityMs: Date.now(), unread: 2, muted: false, markedUnread: false,
                                    accountColor: "#3A6593", accountAbbr: "AA", accountName: "Demo Alpha", level: "encrypted" }])
            wait(50)
            cl.focusList()
            const view = cl.children.find(c => c instanceof ListView)
            view.currentIndex = 0
            keyClick(Qt.Key_F10, Qt.ShiftModifier)
            const item = findChild(cl, "markAllReadItem")
            verify(item)
            compare(item.text, "Mark all in Demo Alpha as read")
            item.triggered()
            compare(listAsk.count, 1)
            compare(listAsk.signalArguments[0][0], "a1")
            compare(listAsk.signalArguments[0][1], "Demo Alpha")
            compare(Comfort.calls.length, 0, "nothing is marked before the question")
            findChild(cl, "conversationMenu").close()
        }
        function railItem(label) {
            const out = []
            const walk = it => { for (const c of it.children) { if (c instanceof RailItem) out.push(c); walk(c) } }
            walk(rail)
            return out.find(i => i.label === label)
        }
        function menuEntry(menu, text) {
            for (let i = 0; i < menu.count; i++)
                if (menu.itemAt(i).text === text)
                    return menu.itemAt(i)
            return null
        }
        function test_shift_f10_on_an_area_tile_opens_its_menu_with_mark_all_as_read() {
            const menu = rail.areaContextMenu
            railItem("Work").forceActiveFocus()
            keyClick(Qt.Key_F10, Qt.ShiftModifier)
            tryVerify(() => menu.opened)
            verify(menuEntry(menu, "Rename").visible)
            const read = findChild(menu, "areaMarkAllReadItem")
            compare(read.text, "Mark all as read")
            read.triggered()
            menu.close()
            compare(railAsk.count, 1)
            compare(JSON.stringify(Array.from(railAsk.signalArguments[0])), JSON.stringify(["", "w", "", "Work"]))
            // "All": only the mark, no rename or delete.
            railItem("All").forceActiveFocus()
            keyClick(Qt.Key_Menu)
            tryVerify(() => menu.opened)
            verify(!menuEntry(menu, "Rename").visible)
            verify(!menuEntry(menu, "Delete").visible)
            findChild(menu, "areaMarkAllReadItem").triggered()
            menu.close()
            compare(JSON.stringify(Array.from(railAsk.signalArguments[1])), JSON.stringify(["", "", "", "All"]))
            compare(Comfort.calls.length, 0)
        }
        function test_the_space_bar_offers_the_mark_for_a_chosen_space_with_unread_messages() {
            const sp = (unread, selected) => ({ key: "m:a|!top", account: "m:a", accountName: "Demo", id: "!top", name: "Demo Top",
                                                depth: 0, invited: false, rooms: 2, unread: unread, selected: selected })
            App.spacesEmit({ available: true, current: "", spaces: [sp(3, false)] })
            wait(30)
            const button = findChild(bar, "spaceMarkReadButton")
            verify(!button.visible, "no space chosen")
            App.spacesEmit({ available: true, current: "m:a|!top", spaces: [sp(0, true)] })
            wait(30)
            verify(!button.visible, "nothing unread")
            App.spacesEmit({ available: true, current: "m:a|!top", spaces: [sp(3, true)] })
            wait(30)
            verify(button.visible)
            button.forceActiveFocus()
            keyClick(Qt.Key_Return)
            compare(JSON.stringify(Array.from(spaceAsk.signalArguments[0])), JSON.stringify(["m:a", "!top", "Demo Top"]))
            compare(Comfort.calls.length, 0)
            App.spacesEmit({ available: false })
        }
    }
}
