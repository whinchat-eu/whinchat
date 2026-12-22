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
