import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The composer: mentions with a list of people, Markdown keys, the reply and edit bar,
// drafts per conversation, and the buttons the backend allows (mock App and Messaging).
Item {
    width: 520; height: 300

    Composer {
        id: composer
        width: parent.width
        y: 200
        accountId: "corp:alpha"
        convId: "c1"
        caps: Messaging.capsObject["corp:alpha"] || ({})
    }

    Loader {
        id: windowComposer
        active: false
        sourceComponent: Component { Composer { accountId: "corp:alpha"; convId: "c3" } }
    }

    TestCase {
        name: "Composer"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Privacy.locked = false
            Messaging.capsOverride = ({})
            Messaging.calls = []
            Messaging.drafts = ({})
            Messaging.clearPeople()
            App.selectConversation("corp:alpha", "c1")
            composer.accountId = "corp:alpha"
            composer.convId = "c1"
            composer.caps = Qt.binding(() => Messaging.capsObject["corp:alpha"] || ({}))
            composer.input.clear()
            composer.replyInfo = null
            composer.editId = ""
            composer.picked = []
            wait(40)
        }
        function type(text) { for (const ch of text) keyClick(ch) }
        function called(prefix) { return Messaging.calls.some(c => c.indexOf(prefix) === 0) }

        function test_the_input_keeps_its_room_in_a_narrow_window() {
            const frame = findChild(composer, "composerFrame"), send = findChild(composer, "sendButton")
            const buttons = ["attachButton", "recordButton", "pollButton", "sendLater", "formatToggle"]
                .map(n => findChild(composer, n)).filter(b => b && b.visible)
            verify(buttons.length >= 3)
            for (const w of [360, 900]) {
                composer.width = w
                wait(40)
                verify(frame.width >= 200, w + ": input " + frame.width)
                for (const b of buttons.concat([send])) {
                    const p = b.mapToItem(composer, 0, 0)
                    verify(p.x >= 0 && p.x + b.width <= w + 0.5, w + ": " + b.objectName + " inside: " + p.x + "+" + b.width)
                }
            }
            // Wide: the buttons, the input and the send button share one line.
            compare(Math.round(buttons[0].mapToItem(composer, 0, buttons[0].height).y),
                    Math.round(send.mapToItem(composer, 0, send.height).y))
            composer.width = 520
        }
        function test_a_mention_is_picked_from_the_list_with_the_keyboard() {
            composer.focusInput()
            type("Hello @Br")
            tryVerify(() => composer.people.length === 2)
            verify(composer.mentionOpen)
            keyClick(Qt.Key_Down)
            compare(composer.mentionIndex, 1)
            keyClick(Qt.Key_Return)
            compare(composer.input.text, "Hello @Demo Brenda ")
            compare(composer.picked.length, 1)
            compare(composer.picked[0].id, "u2")
            verify(!composer.mentionOpen)
            composer.send()
            verify(called("send c1 reply= Hello @Demo Brenda"))
            compare(composer.picked.length, 0)
            const row = App.history["corp:alpha|c1"].slice(-1)[0]
            compare(JSON.parse(row.mentionsJson)[0].id, "u2")
        }
        function test_escape_closes_the_list_and_a_plain_at_sign_asks_for_nothing() {
            composer.focusInput()
            type("mail me @")
            wait(300)
            verify(!composer.mentionOpen)
            type("br")
            tryVerify(() => composer.mentionOpen)
            keyClick(Qt.Key_Escape)
            verify(!composer.mentionOpen)
            compare(composer.input.text, "mail me @br", "the text stays")
        }
        function test_no_mentions_when_the_backend_has_none() {
            Messaging.capsOverride = ({ "corp:alpha": { mentions: false } })
            wait(40)
            composer.focusInput()
            type("hi @Br")
            wait(300)
            verify(!composer.mentionOpen)
            verify(!called("people"))
        }
        function test_markdown_keys_wrap_the_selection() {
            composer.focusInput()
            type("word")
            composer.input.selectAll()
            keyClick(Qt.Key_B, Qt.ControlModifier)
            compare(composer.input.text, "**word**")
            composer.input.clear()
            keyClick(Qt.Key_I, Qt.ControlModifier)
            compare(composer.input.text, "**")
            compare(composer.input.cursorPosition, 1)
            type("x")
            compare(composer.input.text, "*x*")
            composer.input.clear()
            keyClick(Qt.Key_E, Qt.ControlModifier)
            type("code")
            compare(composer.input.text, "`code`")
        }
        function test_reply_and_edit_bars_have_a_way_out() {
            composer.startReply({ id: "m1", sender: "Demo Bravo", preview: "Hello" })
            compare(composer.replyInfo.id, "m1")
            keyClick(Qt.Key_Escape)
            compare(composer.replyInfo, null, "Escape cancels the reply")
            composer.input.text = "half typed"
            composer.startEdit("m9", "the old text", [])
            verify(composer.editing)
            compare(composer.input.text, "the old text")
            keyClick(Qt.Key_Escape)
            verify(!composer.editing)
            compare(composer.input.text, "half typed", "what was typed comes back")
        }
        function test_an_empty_edit_is_not_sent() {
            composer.startEdit("m9", "old", [])
            composer.input.clear()
            composer.send()
            verify(!called("edit"))
            verify(composer.editing, "still editing")
            composer.cancelBar()
        }
        function test_each_conversation_keeps_its_own_draft() {
            composer.input.text = "draft for one"
            composer.convId = "c2"
            compare(composer.input.text, "", "the other conversation starts empty")
            composer.input.text = "draft for two"
            composer.convId = "c1"
            compare(composer.input.text, "draft for one")
            composer.convId = "c2"
            compare(composer.input.text, "draft for two")
            composer.input.clear()
            composer.convId = "c1"
            composer.input.clear()
            composer.convId = "c2"
            compare(composer.input.text, "")
        }
        function test_the_quote_bar_is_part_of_the_draft_and_survives_a_switch() {
            composer.replyInfo = { id: "m1", sender: "Demo Bravo", text: "the first line" }
            wait(30)
            composer.convId = "c2"
            compare(composer.replyInfo, null, "the other conversation has no quote")
            composer.convId = "c1"
            verify(composer.replyInfo !== null, "the quote comes back")
            compare(composer.replyInfo.id, "m1")
            compare(composer.replyInfo.sender, "Demo Bravo")
            composer.replyInfo = null
            wait(30)
            tryVerify(() => Messaging.draftOf("corp:alpha", "c1") === "")
        }
        // The panic lock: a chat window only hides, so the composer itself lets go of the text.
        function test_the_lock_empties_the_field_and_the_unlock_brings_the_draft_back() {
            composer.input.text = "half a thought"
            composer.replyInfo = { id: "m1", sender: "Demo Bravo", preview: "the first line" }
            composer.flushPending()
            verify(Messaging.draftOf("corp:alpha", "c1").indexOf("half a thought") >= 0)
            Privacy.locked = true
            compare(composer.input.text, "")
            compare(composer.replyInfo, null)
            wait(700)
            verify(Messaging.draftOf("corp:alpha", "c1").indexOf("half a thought") >= 0, "the lock deletes nothing")
            Privacy.locked = false
            compare(composer.input.text, "half a thought")
            compare(composer.replyInfo.id, "m1")
            compare(composer.replyInfo.sender, "Demo Bravo")
            // Deleted while locked (the choice "delete the drafts when locking"): it stays gone.
            Privacy.locked = true
            Messaging.drafts = ({})
            Privacy.locked = false
            compare(composer.input.text, "")
            compare(composer.replyInfo, null)
        }
        function test_an_edit_under_way_ends_with_the_lock() {
            composer.input.text = "my draft"
            composer.flushPending()
            composer.startEdit("m9", "old text", [])
            Privacy.locked = true
            verify(!composer.editing)
            compare(composer.input.text, "")
            Privacy.locked = false
            verify(!composer.editing)
            compare(composer.input.text, "my draft")
        }
        // An edit started right after typing: the draft stays the typed text, not the edited one.
        function test_an_edit_started_right_after_typing_keeps_the_draft() {
            composer.input.forceActiveFocus()
            type("mine")
            composer.startEdit("m9", "old text", [])
            compare(Util.parseObject(Messaging.draftOf("corp:alpha", "c1")).text, "mine")
            wait(700)
            compare(Util.parseObject(Messaging.draftOf("corp:alpha", "c1")).text, "mine", "the edit is not the draft")
            composer.cancelEdit()
            compare(composer.input.text, "mine")
        }
        // Quitting: what was typed in the last moment goes to the core before its last write.
        function test_the_last_key_presses_are_saved_when_the_program_ends() {
            composer.input.forceActiveFocus()
            type("bye")
            compare(Messaging.draftOf("corp:alpha", "c1"), "", "the timer has not saved yet")
            composer.flushPending()
            compare(Util.parseObject(Messaging.draftOf("corp:alpha", "c1")).text, "bye")
            Messaging.drafts = ({})
            composer.flushPending()
            compare(Messaging.draftOf("corp:alpha", "c1"), "", "nothing pending, nothing saved")
        }
        // A chat window closes right after a key press: the draft is not lost with its composer.
        function test_a_composer_that_goes_away_saves_what_was_waiting() {
            windowComposer.active = true
            const c = windowComposer.item
            c.input.text = "typed just before closing"
            verify(Messaging.draftOf("corp:alpha", "c3") === "")
            windowComposer.active = false
            wait(20)
            compare(Util.parseObject(Messaging.draftOf("corp:alpha", "c3")).text, "typed just before closing")
            Messaging.drafts = ({})
        }
        function test_a_quoted_text_is_marked_line_by_line() {
            compare(composer.quoted("one\n\ntwo"), "> one\n>\n> two\n")
            composer.insertQuote("a b")
            compare(composer.input.text, "> a b\n")
            composer.insertQuote("more")
            compare(composer.input.text, "> a b\n> more\n", "a second quote starts on its own line")
            const huge = "x".repeat(3000)
            verify(composer.quoted(huge).length < 2100, "a very long text is cut")
            composer.input.clear()
            composer.insertQuote("   ")
            compare(composer.input.text, "", "nothing to quote")
        }
        function test_a_sent_message_leaves_no_draft() {
            composer.input.text = "going out"
            composer.send()
            compare(Messaging.draftOf("corp:alpha", "c1"), "")
        }
        function test_the_attach_button_follows_the_backend() {
            verify(composer.canAttach)
            Messaging.capsOverride = ({ "corp:alpha": { attachments: false } })
            wait(40)
            verify(!composer.canAttach)
            Messaging.capsOverride = ({ "corp:alpha": { maxAttachmentBytes: 0 } })
            wait(40)
            verify(!composer.canAttach)
        }
        function test_the_attach_button_asks_for_a_file() {
            const spy = createTemporaryObject(spyComponent, composer)
            composer.attachRequested()
            compare(spy.count, 1)
        }
        function test_an_emoji_lands_at_the_cursor() {
            composer.input.text = "ab"
            composer.input.cursorPosition = 1
            composer.insertAt("\u{1F600}")
            compare(composer.input.text, "a\u{1F600}b")
        }
        Component { id: spyComponent; SignalSpy { target: composer; signalName: "attachRequested" } }
    }
}
