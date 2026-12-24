import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Pinned messages and threads in the pane (mock App, Messaging and Convo): the bar, the menu
// entries gated on the capabilities, the thread chip and the thread panel with its composer.
Item {
    width: 1100; height: 800

    MessageView { id: view; x: 0; width: 700; height: parent.height; pane: 0 }
    ThreadPanel { id: panel; x: 700; width: 400; height: parent.height }
    SignalSpy { id: asked; target: view; signalName: "threadRequested" }

    TestCase {
        name: "ConvoFeatures"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Theme.scale = 1.0; Theme.compact = false
            Messaging.capsOverride = ({})
            // The formatting bar of the composer grows the composer (and shrinks the list) a moment
            // after the capabilities arrive, which would rebuild the bubbles under the test.
            App.setUi("formatBar", "false")
            Messaging.calls = []
            Convo.calls = []
            Convo.pinsMap = ({})
            Convo.threadJson = ""
            Convo.touch()
            asked.clear()
            App.selectConversation("corp:alpha", "c2")
            wait(80)
        }
        function cleanup() { view.actionMenu.close(); App.setUi("formatBar", "true"); Privacy.locked = false }
        function caps(extra) { Messaging.capsOverride = ({ "corp:alpha": extra }) }
        function bubble(id) {
            const list = view.messageList
            for (let i = 0; i < list.count; i++) {
                list.positionViewAtIndex(i, ListView.Contain)
                const b = list.itemAtIndex(i)
                if (b && b.msgId === id)
                    return b
            }
            return null
        }
        function findAll(root, name) {
            const out = []
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                if (it.objectName === name) out.push(it)
                for (const c of (it.children || [])) walk(c)
                for (const c of (it.data || [])) walk(c)
                for (const c of (it.contentData || [])) walk(c)
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return out
        }
        function find(root, name) { return findAll(root, name)[0] || null }
        function press(item) { verify(item); item.forceActiveFocus(); keyClick(Qt.Key_Space) }
        function lastCall(op) {
            const c = Convo.calls.filter(x => x.op === op)
            return c.length ? c[c.length - 1] : null
        }
        function menuItem(name) {
            const m = view.actionMenu
            for (let i = 0; i < m.count; i++) {
                const it = m.itemAt(i)
                if (it && it.objectName === name) return it
            }
            return null
        }
        function pins(list) {
            const map = {}
            map["corp:alpha|c2"] = list
            Convo.pinsMap = map
            Convo.touch()
        }
        function mark(id, convo) {
            App.mutateMessages("corp:alpha", "c2", list => {
                list.find(m => m.id === id).convoJson = JSON.stringify(convo)
                return list
            })
            wait(50)
        }

        // ---- pinned messages ----
        function test_the_bar_shows_the_newest_pin_and_cycles_through_them() {
            caps({ pins: true })
            wait(50)
            const bar = find(view, "pinLine")
            verify(bar)
            verify(!bar.visible, "no pins, no bar")
            pins([{ id: "rich1", sender: "Demo Delta", preview: "Release notes", sentAtMs: 1 },
                  { id: "reply1", sender: "Demo Alpha", preview: "Thanks", sentAtMs: 2 }])
            tryVerify(() => bar.visible)
            verify(findAll(view, "pinLine")[0].children[0].text.indexOf("Thanks") >= 0, "the newest pin comes first")
            const jumped = []
            const barItem = bar.parent.parent
            barItem.jumpRequested.connect(id => jumped.push(id))
            barItem.jumpCurrent()
            barItem.jumpCurrent()
            barItem.jumpCurrent()
            compare(jumped.join(","), "reply1,rich1,reply1", "it moves on to the next pin and wraps")
        }
        function test_a_pin_in_the_shown_history_is_reached_in_place() {
            App.clearJump()
            view.jumpToPin("rich1")
            compare(view.highlightId, "rich1")
            compare(App.jumpMessage, "", "the core is not asked to select anything")
            compare(App.currentKey, "corp:alpha|c2")
        }
        function test_a_pin_that_is_not_loaded_is_opened_by_the_first_pane_only() {
            App.clearJump()
            view.jumpToPin("not-loaded")
            compare(App.jumpMessage, "not-loaded")
        }
        function test_the_pin_line_answers_the_press_action_of_a_screen_reader() {
            caps({ pins: true })
            pins([{ id: "rich1", sender: "Demo Delta", preview: "Release notes", sentAtMs: 1 }])
            const line = find(view, "pinLine")
            tryVerify(() => line.visible)
            const jumped = []
            line.parent.parent.jumpRequested.connect(id => jumped.push(id))
            line.Accessible.pressAction()
            compare(jumped.join(","), "rich1")
        }
        function test_a_backend_without_pins_shows_nothing() {
            caps({ pins: false })
            pins([{ id: "rich1", sender: "Demo Delta", preview: "Release notes", sentAtMs: 1 }])
            wait(80)
            verify(!find(view, "pinLine").visible)
            verify(!lastCall("pinsLoad"), "nothing is fetched")
            view.openMenu(bubble("rich1"), 10, 10)
            tryVerify(() => view.actionMenu.opened)
            verify(!menuItem("pinItem").visible, "no pin entry")
            verify(!menuItem("threadItem").visible, "no thread entry")
        }
        function test_the_menu_pins_and_unpins_and_the_conversation_asks_for_its_pins() {
            caps({ pins: true })
            tryVerify(() => lastCall("pinsLoad") !== null)
            compare(lastCall("pinsLoad").conv, "c2")
            view.openMenu(bubble("rich1"), 10, 10)
            tryVerify(() => view.actionMenu.opened)
            const item = menuItem("pinItem")
            verify(item.visible)
            compare(item.text, "Pin message")
            item.triggered()
            compare(lastCall("pin").message, "rich1")
            view.actionMenu.close()
            tryVerify(() => find(view, "pinLine").visible)
            view.openMenu(bubble("rich1"), 10, 10)
            tryVerify(() => view.actionMenu.opened)
            compare(menuItem("pinItem").text, "Unpin message")
            menuItem("pinItem").triggered()
            compare(lastCall("unpin").message, "rich1")
            tryVerify(() => !find(view, "pinLine").visible)
        }
        function test_the_bar_unpins_the_shown_message() {
            caps({ pins: true })
            pins([{ id: "rich1", sender: "Demo Delta", preview: "Release notes", sentAtMs: 1 }])
            tryVerify(() => find(view, "pinLine").visible)
            press(find(view, "pinRemove"))
            compare(lastCall("unpin").message, "rich1")
        }
        function test_the_list_of_pins_has_every_pin_newest_first() {
            caps({ pins: true })
            pins([{ id: "a", sender: "Demo Delta", preview: "one", sentAtMs: 1 },
                  { id: "b", sender: "Demo Delta", preview: "two", sentAtMs: 2 },
                  { id: "c", sender: "Demo Delta", preview: "three", sentAtMs: 3 }])
            tryVerify(() => find(view, "pinList").visible)
            find(view, "pinList").clicked()
            tryVerify(() => findAll(view, "pinEntry").length === 3)
            const texts = findAll(view, "pinEntry").map(i => i.text)
            verify(texts[0].indexOf("three") > 0 && texts[2].indexOf("one") > 0)
        }
        function test_a_pin_entry_shows_foreign_markup_as_text() {
            caps({ pins: true })
            // An `<img>` in the label of a Qt menu entry ends the program (Qt 6.12) and loads the
            // picture from its server; the entry shows the sender's text as plain text.
            pins([{ id: "a", sender: "<b>Demo</b>", preview: "<img src=\"p.png\">", sentAtMs: 1 },
                  { id: "b", sender: "Demo Delta", preview: "two", sentAtMs: 2 }])
            tryVerify(() => find(view, "pinList").visible)
            find(view, "pinList").clicked()
            tryVerify(() => findAll(view, "pinEntry").length === 2)
            const entry = findAll(view, "pinEntry")[1]
            compare(entry.contentItem.textFormat, Text.PlainText)
            verify(entry.contentItem.text.indexOf("<img") > 0, entry.contentItem.text)
        }

        // ---- threads ----
        function test_a_root_shows_how_many_replies_and_opens_its_thread() {
            caps({ threads: true })
            mark("rich1", { replies: 3, mentionsMe: false })
            const b = bubble("rich1")
            verify(b)
            const chip = find(b, "threadChip")
            verify(chip.visible)
            verify(chip.Accessible.name.indexOf("3 replies") >= 0, chip.Accessible.name)
            compare(chip.focusPolicy, Qt.StrongFocus, "reachable with Tab")
            press(chip)
            compare(asked.count, 1)
            compare(asked.signalArguments[0][2], "rich1")
            // An answer names its root.
            mark("reply1", { replies: 0, mentionsMe: false, threadRoot: "rich1" })
            const r = bubble("reply1")
            verify(find(r, "threadChip").visible)
            compare(r.threadRootId, "rich1")
        }
        function test_a_backend_without_threads_shows_no_chip() {
            caps({ threads: false })
            mark("rich1", { replies: 3, mentionsMe: false })
            verify(!find(bubble("rich1"), "threadChip").visible)
        }
        function test_reply_in_thread_is_in_the_menu_and_not_for_a_message_that_is_not_sent() {
            caps({ threads: true })
            view.openMenu(bubble("rich1"), 10, 10)
            tryVerify(() => view.actionMenu.opened)
            verify(menuItem("threadItem").visible)
            compare(menuItem("threadItem").text, "Reply in thread")
            menuItem("threadItem").triggered()
            compare(asked.count, 1)
            view.actionMenu.close()
            // A deleted message cannot start one.
            const gone = bubble("gone1")
            verify(!gone.canThread)
        }
        function test_the_panel_shows_the_root_and_the_answers_and_sends_into_the_thread() {
            verify(!panel.visible)
            Convo.threadJson = JSON.stringify({ accountId: "corp:alpha", convId: "c2", rootId: "rich1",
                root: { id: "rich1", sender: "Demo Delta", text: "The root", html: "The root", sentAtMs: 1000, fromMe: false },
                count: 1,
                replies: [{ id: "r1", sender: "Demo Alpha", text: "An answer", html: "An answer", sentAtMs: 2000, fromMe: true }] })
            tryVerify(() => panel.visible)
            compare(panel.entries.length, 2)
            const send = find(panel, "threadSend")
            verify(!send.enabled, "nothing to send yet")
            const input = find(panel, "threadInput")
            input.forceActiveFocus()
            input.text = "  second answer "
            tryVerify(() => send.enabled)
            press(send)
            const call = lastCall("sendInThread")
            verify(call)
            compare(call.account, "corp:alpha")
            compare(call.conv, "c2")
            compare(call.root, "rich1")
            compare(call.text, "second answer", "trimmed")
            compare(input.text, "")
            let closed = 0
            panel.closeRequested.connect(() => closed++)
            press(find(panel, "threadClose"))
            compare(closed, 1)
        }
        function test_the_lock_empties_the_answer_field() {
            Convo.threadJson = JSON.stringify({ accountId: "corp:alpha", convId: "c2", rootId: "rich1",
                root: { id: "rich1", sender: "Demo Delta", text: "The root", html: "The root", sentAtMs: 1000, fromMe: false },
                count: 0, replies: [] })
            tryVerify(() => panel.visible)
            const input = find(panel, "threadInput")
            input.text = "half an answer"
            Privacy.locked = true
            compare(input.text, "", "the lock leaves no text behind")
            Privacy.locked = false
            compare(input.text, "", "and the unlock brings none back")
        }
        function test_a_root_that_is_not_loaded_says_so() {
            Convo.threadJson = JSON.stringify({ accountId: "corp:alpha", convId: "c2", rootId: "old",
                root: null, count: 1,
                replies: [{ id: "r1", sender: "Demo Alpha", text: "An answer", html: "An answer", sentAtMs: 2000, fromMe: true }] })
            tryVerify(() => panel.visible)
            compare(panel.entries.length, 1)
        }
    }
}
