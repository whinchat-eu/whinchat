import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"
import "../WindowGeometry.js" as Geo

// Chats in windows of their own (docs/windows.md): where a remembered window may go, the
// windows following the core's list, the title as the accessible name, closing and the focus.
Item {
    id: top
    width: 300; height: 400

    ChatWindows { id: wins }
    ConversationList { id: cl; width: 300; height: 300; visible: false }

    TestCase {
        name: "Windows"; when: windowShown
        readonly property var screens: [{ x: 0, y: 0, width: 1920, height: 1080 }, { x: 1920, y: 0, width: 1280, height: 1024 }]

        function init() {
            App.load("en")
            Windows.reset()
            wins.sync()
        }
        function chat(i) { return wins.instances.objectAt(i) }

        // ---- the clamp of a remembered place ----
        function test_geometry_inside_stays() {
            const g = Geo.clamp({ x: 100, y: 80, w: 600, h: 500 }, screens, 320, 360)
            compare(JSON.stringify(g), JSON.stringify({ x: 100, y: 80, w: 600, h: 500 }))
        }
        function test_geometry_on_second_screen_stays() {
            const g = Geo.clamp({ x: 2000, y: 50, w: 600, h: 500 }, screens, 320, 360)
            compare(g.x, 2000)
        }
        function test_geometry_of_a_gone_monitor_goes_to_the_first_screen_centred() {
            const g = Geo.clamp({ x: 5000, y: 3000, w: 600, h: 500 }, [screens[0]], 320, 360)
            compare(g.x, 660)
            compare(g.y, 290)
            compare(g.w, 600)
        }
        function test_geometry_partly_outside_is_moved_in() {
            const g = Geo.clamp({ x: 1700, y: 900, w: 600, h: 500 }, [screens[0]], 320, 360)
            compare(g.x, 1320)
            compare(g.y, 580)
        }
        function test_geometry_too_big_or_too_small_is_cut() {
            const big = Geo.clamp({ x: 0, y: 0, w: 9000, h: 9000 }, [screens[0]], 320, 360)
            compare(big.w, 1920)
            compare(big.h, 1080)
            const small = Geo.clamp({ x: 10, y: 10, w: 50, h: 50 }, [screens[0]], 320, 360)
            compare(small.w, 320)
            compare(small.h, 360)
        }
        function test_geometry_nothing_to_restore() {
            compare(Geo.clamp(null, screens, 320, 360), null)
            compare(Geo.clamp({ x: 0, y: 0, w: 0, h: 10 }, screens, 320, 360), null)
            compare(Geo.clamp({ x: NaN, y: 0, w: 10, h: 10 }, screens, 320, 360), null)
            compare(Geo.clamp({ x: 0, y: 0, w: 400, h: 400 }, [], 320, 360), null)
        }
        function test_next_window_index_wraps() {
            compare(Geo.nextIndex(3, 0, 1), 1)
            compare(Geo.nextIndex(3, 2, 1), 0)
            compare(Geo.nextIndex(3, 0, -1), 2)
            compare(Geo.nextIndex(3, -1, 1), 0)
            compare(Geo.nextIndex(3, -1, -1), 2)
            compare(Geo.nextIndex(0, -1, 1), -1)
        }

        // ---- the windows follow the core ----
        function test_a_window_comes_and_goes_with_the_core() {
            compare(wins.count, 0)
            Windows.open("a1", "c1")
            compare(wins.count, 1)
            compare(chat(0).winId, 1)
            compare(chat(0).title, "Chat: Chat 1", "the title is the accessible name")
            Windows.open("a1", "c2")
            compare(wins.count, 2)
            const first = chat(0)
            Windows.close(2)
            compare(wins.count, 1)
            verify(chat(0) === first, "the window that stays is not rebuilt")
            Windows.close(1)
            compare(wins.count, 0)
        }
        function test_a_chat_that_has_a_window_is_found_and_not_opened_twice() {
            Windows.open("a1", "c1")
            verify(wins.windowOf("a1", "c1") !== null)
            compare(wins.windowOf("a1", "c9"), null)
            const before = Windows.raise.n
            Windows.open("a1", "c1")
            compare(wins.count, 1)
            verify(Windows.raise.n > before, "the window is asked to come forward")
        }
        function test_no_more_than_the_maximum() {
            for (let i = 0; i < 10; i++)
                Windows.open("a1", "c" + i)
            compare(wins.count, Windows.max)
            compare(Windows.max, 8)
        }

        // ---- one window ----
        function test_closing_the_window_tells_the_core() {
            Windows.open("a1", "c1")
            chat(0).close()
            const c = Windows.calls.filter(x => x.name === "close")
            compare(c.length, 1)
            compare(c[0].args[0], 1)
        }
        function test_the_window_shows_its_conversation() {
            Windows.open("a1", "c1")
            const w = chat(0)
            compare(w.info.convId, "c1")
            compare(w.messages.convKey, "a1|c1")
            compare(w.messages.title, "Chat 1")
            verify(w.messages.second, "it takes its header from its own state")
            verify(w.messages.hasConversation)
        }
        function test_a_remembered_place_is_restored_inside_the_screen() {
            Windows.open("a1", "c1")
            const entry = Windows.list[0]
            Windows.close(1)
            // The core keeps the place; a window of the chat gets it back.
            Windows.list = [Object.assign({}, entry, { id: 7, geometry: { x: -9000, y: -9000, w: 500, h: 450 } })]
            wins.sync()
            const w = chat(0)
            verify(w.x >= 0 && w.y >= 0, "inside a screen that exists: " + w.x + "," + w.y)
            compare(w.width, 500)
            compare(w.height, 450)
        }
        function test_the_person_working_in_a_window_is_told_to_the_core() {
            Windows.open("a1", "c1")
            const w = chat(0)
            w.show()
            w.requestActivate()
            tryVerify(() => w.inUse, 2000)
            tryVerify(() => Windows.focused === 1, 2000)
            w.hide()
            tryVerify(() => Windows.focused === 0, 2000)
        }
        function test_the_title_follows_the_language() {
            Windows.open("a1", "c1")
            App.load("de")
            compare(chat(0).windowName, "Chat: Chat 1")
            App.load("fr")
            compare(chat(0).windowName, "Discussion : Chat 1")
            App.load("en")
        }

        // ---- the list offers the entry ----
        function test_the_list_offers_a_window_while_there_is_room() {
            verify(cl.canDetach("a1", "c1"))
            for (let i = 0; i < 8; i++)
                Windows.open("a1", "c" + i)
            verify(!cl.canDetach("a1", "c9"), "full")
            verify(cl.canDetach("a1", "c3"), "its window comes to the front")
        }

        // ---- dialogs, the lock and the thread entries of a window of its own ----
        function thread(conv, root) {
            return JSON.stringify({ accountId: "corp:alpha", convId: conv, rootId: root, count: 1,
                root: { id: root, sender: "Demo Delta", text: "root", sentAtMs: 1, fromMe: false, deleted: false, pending: false, failed: false },
                replies: [] })
        }
        function test_a_window_of_its_own_has_the_thread_entries_and_its_panel() {
            App.init()
            Messaging.capsOverride = ({ "corp:alpha": { threads: true } })
            Windows.open("corp:alpha", "c2")
            const w = chat(0)
            compare(w.messages.caps.threads, true)
            // "Reply in thread" of the window asks the core to open the thread.
            Convo.calls = []
            w.messages.threadRequested("corp:alpha", "c2", "rich1")
            verify(Convo.calls.some(c => c.op === "threadOpen" && c.root === "rich1"))
            // The panel shows the thread of this chat, and only that one.
            Convo.threadJson = thread("c3", "x")
            verify(!w.threadPanel.open, "a thread of another chat is not shown here")
            Convo.threadJson = thread("c2", "rich1")
            tryVerify(() => w.threadPanel.open)
            Convo.threadJson = ""
            Messaging.capsOverride = ({})
        }
        function test_the_thread_of_a_chat_with_a_window_is_not_shown_in_the_main_window() {
            // The rule the main window's panel uses (Main.qml): `!windowOf(account, conv)`.
            Windows.open("corp:alpha", "c2")
            verify(wins.windowOf("corp:alpha", "c2") !== null)
            verify(wins.windowOf("corp:alpha", "c3") === null)
        }
        function test_closing_the_window_closes_its_thread() {
            Windows.open("corp:alpha", "c2")
            const w = chat(0)
            Convo.threadJson = thread("c2", "rich1")
            Convo.calls = []
            w.closeWindow()
            verify(Convo.calls.some(c => c.op === "threadClose"))
            Convo.threadJson = ""
        }
        function test_the_pin_bar_and_the_poll_dialog_are_in_the_window() {
            Messaging.capsOverride = ({ "corp:alpha": { pins: true, polls: true } })
            Convo.pinsMap = ({ "corp:alpha|c2": [{ id: "m1", sender: "Demo Delta", preview: "pinned", sentAtMs: 1 }] })
            Convo.touch()
            Windows.open("corp:alpha", "c2")
            const w = chat(0)
            tryVerify(() => w.messages.pinnedBar.visible)
            Convo.calls = []
            w.messages.pollAsk.ask("corp:alpha", "c2")
            w.messages.pollAsk.questionField.text = "Q"
            w.messages.pollAsk.setAnswer(0, "A")
            w.messages.pollAsk.setAnswer(1, "B")
            w.messages.pollAsk.submit()
            verify(Convo.calls.some(c => c.op === "pollCreate" && c.conv === "c2"))
            Convo.pinsMap = ({})
            Convo.touch()
            Messaging.capsOverride = ({})
        }
        function test_the_keys_of_the_window_rest_under_every_dialog() {
            Windows.open("a1", "c1")
            const w = chat(0)
            verify(!w.modalOpen)
            w.messages.pictureViewer.open()
            tryVerify(() => w.modalOpen)
            w.messages.pictureViewer.close()
            tryVerify(() => !w.modalOpen)
            w.messages.fileGallery.open()
            tryVerify(() => w.modalOpen)
            w.messages.fileGallery.close()
            tryVerify(() => !w.modalOpen)
            w.messages.pollAsk.ask("a1", "c1")
            tryVerify(() => w.modalOpen)
            w.messages.pollAsk.close()
            tryVerify(() => !w.modalOpen)
        }
        function test_the_panic_lock_closes_what_a_window_of_its_own_has_open() {
            Windows.open("a1", "c1")
            const w = chat(0)
            w.messages.pollAsk.ask("a1", "c1")
            w.messages.fileGallery.open()
            tryVerify(() => w.modalOpen)
            Privacy.locked = true
            tryVerify(() => !w.messages.pollAsk.visible && !w.messages.fileGallery.visible)
            Privacy.locked = false
            wait(50)
            verify(!w.modalOpen, "nothing comes back with the unlock")
        }
        function test_a_pin_of_a_window_never_selects_in_the_main_window() {
            Windows.open("a1", "c1")
            App.clearJump()
            const key = App.currentKey
            chat(0).messages.jumpToPin("not-loaded")
            compare(App.jumpMessage, "")
            compare(App.currentKey, key)
        }
        function test_a_picture_closes_when_the_conversation_changes() {
            Windows.open("a1", "c1")
            const w = chat(0)
            w.messages.pictureViewer.open()
            tryVerify(() => w.messages.pictureViewer.visible)
            Windows.list = [Object.assign({}, Windows.list[0], { convId: "c2", key: "a1|c2" })]
            tryVerify(() => !w.messages.pictureViewer.visible)
        }
    }
}
