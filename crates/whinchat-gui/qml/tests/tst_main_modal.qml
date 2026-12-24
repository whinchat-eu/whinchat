import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The shortcuts of the main window rest under every dialog (Main.qml `modalOpen`), and the panic
// lock closes the dialogs of the newer stages too.
Item {
    width: 400; height: 400
    Main { id: win; visible: false }

    TestCase {
        name: "MainModal"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Privacy.locked = false
            win.closePopups()
            wait(30)
        }
        function test_nothing_open_nothing_modal() {
            verify(!win.modalOpen)
        }
        function test_viewer_gallery_poll_and_space_rooms_count_as_modal() {
            const v = win.pane0
            verify(v)
            for (const open of [() => v.pictureViewer.open(), () => v.fileGallery.open(),
                    () => v.pollAsk.ask("corp:alpha", "c2"), () => win.spaceRoomsDialog.show("corp:alpha", "s1", "Space", false)]) {
                open()
                tryVerify(() => win.modalOpen)
                win.closePopups()
                tryVerify(() => !win.modalOpen)
            }
        }
        function test_the_menu_of_the_conversation_list_counts_as_modal() {
            const m = win.sidebarItem.conversationList.contextMenu
            m.popup()
            tryVerify(() => win.modalOpen)
            m.close()
            tryVerify(() => !win.modalOpen)
        }
        // "Mark all as read" asks first; Cancel sends nothing, the lock closes the question.
        function test_mark_all_as_read_asks_and_cancel_sends_nothing() {
            Comfort.reset()
            const d = win.readAllDialog
            d.ask("", "w", "", "Work")
            tryVerify(() => d.opened && win.modalOpen)
            verify(d.message.indexOf("\"Work\"") >= 0, d.message)
            verify(d.message.indexOf("read receipt") >= 0, "the question names the read receipts")
            // The window of this test is not shown: the button stands for the key.
            const find = (it, text) => {
                for (const c of Array.from(it.children).concat(it.contentItem ? [it.contentItem] : [])) {
                    if (c instanceof AppButton && c.text === text) return c
                    const r = find(c, text)
                    if (r) return r
                }
                return null
            }
            find(d.contentItem, "Cancel").clicked()
            tryVerify(() => !d.visible)
            compare(Comfort.calls.length, 0, "Cancel sends nothing")
            d.ask("corp:alpha", "", "", "Demo Alpha")
            tryVerify(() => d.opened)
            find(d.contentItem, "Mark as read").clicked()
            tryVerify(() => !d.visible)
            compare(JSON.stringify(Comfort.calls), JSON.stringify([["markAllRead", "corp:alpha", "", ""]]))
            d.ask("", "", "", "All")
            tryVerify(() => d.opened)
            Privacy.locked = true
            tryVerify(() => !d.visible)
            Privacy.locked = false
            compare(Comfort.calls.length, 1)
        }
        function test_the_lock_closes_the_poll_and_the_space_rooms_and_they_stay_closed() {
            win.pane0.pollAsk.ask("corp:alpha", "c2")
            win.spaceRoomsDialog.show("corp:alpha", "s1", "Space", false)
            tryVerify(() => win.modalOpen)
            Privacy.locked = true
            tryVerify(() => !win.pane0.pollAsk.visible && !win.spaceRoomsDialog.visible)
            Privacy.locked = false
            wait(50)
            verify(!win.modalOpen)
        }
    }
}
