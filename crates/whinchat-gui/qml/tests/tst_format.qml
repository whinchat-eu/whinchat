import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The formatting of the composer: the bar shows only what the service shows, the buttons and
// shortcuts mark the selection, the preview shows the degraded message, the note names what is
// lost, and the bar can be hidden (mock App and Messaging).
Item {
    width: 640; height: 420

    Composer {
        id: composer
        width: parent.width
        y: 200
        accountId: "corp:alpha"
        convId: "c1"
        caps: Messaging.capsObject["corp:alpha"] || ({})
    }

    TestCase {
        name: "Format"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            App.setUi("formatBar", "true")
            Messaging.capsOverride = ({})
            Messaging.calls = []
            Messaging.drafts = ({})
            App.selectConversation("corp:alpha", "c1")
            composer.accountId = "corp:alpha"
            composer.convId = "c1"
            composer.caps = Qt.binding(() => Messaging.capsObject["corp:alpha"] || ({}))
            composer.input.clear()
            composer.previewOn = false
            wait(40)
        }
        function type(text) { for (const ch of text) keyClick(ch) }
        function only(rich) { Messaging.capsOverride = ({ "corp:alpha": { richText: rich } }); wait(40) }
        function names() { return composer.bar.kinds.join(",") }

        function test_the_bar_has_a_button_for_every_kind_the_service_shows() {
            verify(composer.barShown)
            compare(names(), "bold,italic,underline,strike,code,codeBlock,quote,bullets,numbers,heading,link,color")
            for (const k of composer.bar.kinds)
                verify(composer.bar.button(k) !== null, k)
            verify(composer.bar.button("bold").visible)
        }
        function test_the_link_button_is_named_in_the_language_of_the_app() {
            compare(composer.bar.button("link").label, "Link")
            App.language = "fr"; App.load("fr")
            compare(composer.bar.button("link").label, "Lien")
            App.language = "en"; App.load("en")
        }
        function test_a_service_with_less_gets_fewer_buttons() {
            only({ bold: true, italic: true, links: true })
            compare(names(), "bold,italic,link")
            verify(composer.bar.button("underline") === null)
            verify(composer.bar.button("color") === null)
            verify(composer.bar.button("bold") !== null)
        }
        function test_a_service_with_no_formatting_has_no_bar() {
            only({})
            verify(!composer.barShown)
            verify(!composer.bar.visible)
            verify(!composer.formatToggle.visible)
        }
        function test_the_buttons_mark_the_selection() {
            composer.focusInput()
            type("word")
            composer.input.selectAll()
            mouseClick(composer.bar.button("bold"))
            compare(composer.input.text, "**word**")
            composer.input.clear()
            type("under")
            composer.input.selectAll()
            mouseClick(composer.bar.button("underline"))
            compare(composer.input.text, "<u>under</u>")
            composer.input.clear()
            type("gone")
            composer.input.selectAll()
            mouseClick(composer.bar.button("strike"))
            compare(composer.input.text, "~~gone~~")
        }
        function test_line_buttons_prefix_and_unprefix_the_lines() {
            composer.focusInput()
            composer.input.text = "one\ntwo"
            composer.input.selectAll()
            mouseClick(composer.bar.button("bullets"))
            compare(composer.input.text, "- one\n- two")
            composer.input.selectAll()
            mouseClick(composer.bar.button("bullets"))
            compare(composer.input.text, "one\ntwo", "a second press takes it off")
            composer.input.selectAll()
            mouseClick(composer.bar.button("numbers"))
            compare(composer.input.text, "1. one\n2. two")
            composer.input.selectAll()
            mouseClick(composer.bar.button("quote"))
            compare(composer.input.text, "> 1. one\n> 2. two")
        }
        function test_the_heading_button_goes_one_level_deeper_each_time() {
            composer.focusInput()
            composer.input.text = "Title"
            composer.input.cursorPosition = 2
            mouseClick(composer.bar.button("heading"))
            compare(composer.input.text, "# Title")
            mouseClick(composer.bar.button("heading"))
            compare(composer.input.text, "## Title")
            mouseClick(composer.bar.button("heading"))
            compare(composer.input.text, "### Title")
            mouseClick(composer.bar.button("heading"))
            compare(composer.input.text, "Title")
        }
        function test_a_link_and_a_code_block_are_started() {
            composer.focusInput()
            type("site")
            composer.input.selectAll()
            mouseClick(composer.bar.button("link"))
            compare(composer.input.text, "[site]()")
            compare(composer.input.cursorPosition, 7, "the cursor waits where the address goes")
            composer.input.clear()
            mouseClick(composer.bar.button("codeBlock"))
            compare(composer.input.text, "```\n\n```")
        }
        function test_a_colour_comes_from_the_palette_list() {
            composer.focusInput()
            type("hot")
            composer.input.selectAll()
            mouseClick(composer.bar.button("color"))
            const swatch = composer.bar.swatch("red")
            verify(swatch !== null)
            tryVerify(() => swatch.visible)
            mouseClick(swatch)
            compare(composer.input.text, "{color:red}hot{/color}")
            compare(composer.bar.swatches.length, 8)
        }
        function test_the_shortcuts_mark_the_selection() {
            composer.focusInput()
            type("a")
            composer.input.selectAll()
            keyClick(Qt.Key_U, Qt.ControlModifier)
            compare(composer.input.text, "<u>a</u>")
            composer.input.clear()
            type("b")
            composer.input.selectAll()
            keyClick(Qt.Key_X, Qt.ControlModifier | Qt.ShiftModifier)
            compare(composer.input.text, "~~b~~")
            composer.input.clear()
            type("c")
            composer.input.selectAll()
            keyClick(Qt.Key_C, Qt.ControlModifier | Qt.ShiftModifier)
            compare(composer.input.text, "`c`")
            composer.input.clear()
            type("d")
            composer.input.selectAll()
            keyClick(Qt.Key_B, Qt.ControlModifier)
            compare(composer.input.text, "**d**")
        }
        function test_typed_markdown_is_sent_as_typed() {
            composer.focusInput()
            type("**hi** and ~~no~~")
            composer.send()
            verify(Messaging.calls.some(c => c.indexOf("send c1 reply= **hi** and ~~no~~") === 0))
        }
        function test_the_bar_can_be_hidden_and_the_choice_is_kept() {
            verify(composer.bar.visible)
            mouseClick(composer.formatToggle)
            compare(App.formatBar, false)
            verify(!composer.bar.visible)
            verify(composer.formatToggle.visible, "the way back stays")
            mouseClick(composer.formatToggle)
            compare(App.formatBar, true)
            verify(composer.bar.visible)
        }
        function test_the_preview_shows_the_message_as_the_service_gets_it() {
            only({ bold: true })
            composer.focusInput()
            type("**b** ~~s~~")
            verify(!composer.previewBox.visible)
            mouseClick(composer.bar.button("preview") || findChild(composer.bar, "fmt-preview"))
            verify(composer.previewOn)
            tryVerify(() => composer.previewBox.visible)
            tryVerify(() => composer.fmt.plain === "**b** ~~s~~")
            verify(composer.previewBox.Accessible.name.indexOf("Preview") === 0)
            keyClick(Qt.Key_Escape)
            mouseClick(findChild(composer.bar, "fmt-preview"))
            verify(!composer.previewOn)
            verify(!composer.previewBox.visible)
        }
        function test_the_note_names_what_will_be_plain_and_never_blocks() {
            only({ bold: true })
            composer.focusInput()
            type("**ok**")
            wait(300)
            verify(!composer.note.visible, "nothing is lost")
            type(" ~~gone~~ {color:red}x{/color}")
            tryVerify(() => composer.note.visible)
            compare(composer.lostText, "strike-through, colour")
            compare(composer.note.Accessible.name, "Formatting not supported here: strike-through, colour will be sent as plain text")
            composer.send()
            verify(Messaging.calls.some(c => c.indexOf("send c1 reply=") === 0), "it was sent")
            compare(composer.input.text, "")
            wait(300)
            verify(!composer.note.visible)
        }
        function test_the_note_also_shows_without_a_bar() {
            only({})
            composer.focusInput()
            type("*em*")
            tryVerify(() => composer.note.visible)
            compare(composer.lostText, "italic")
        }
        function test_buttons_have_names_and_can_be_reached_by_keyboard() {
            compare(composer.bar.Accessible.role, Accessible.ToolBar)
            verify(composer.bar.Accessible.name !== "")
            for (const k of composer.bar.kinds) {
                const b = composer.bar.button(k)
                verify(b.Accessible.name !== "", k)
                compare(b.focusPolicy, Qt.StrongFocus)
            }
            composer.focusInput()
            type("x")
            composer.input.selectAll()
            const bold = composer.bar.button("bold")
            bold.forceActiveFocus()
            keyClick(Qt.Key_Return)
            compare(composer.input.text, "**x**")
            compare(bold.Accessible.name, "Bold (Ctrl+B)")
        }
    }
}
