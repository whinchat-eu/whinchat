import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Text that another person or a server chose is shown as text, never as Qt rich text: rich
// text loads `<img src>` from any server (an address leak without a click), and an `<img>` in
// a menu entry ends the program on Qt 6.12. Remote pictures are never loaded by QML.
Item {
    width: 800; height: 600

    Component { id: reactionBar; ReactionBar { width: 300 } }
    Component { id: bubble; MessageBubble { width: 400 } }

    TestCase {
        name: "ForeignText"; when: windowShown
        function init() { App.language = "en"; App.init() }

        function test_a_reaction_is_shown_as_plain_text() {
            const bar = createTemporaryObject(reactionBar, parent,
                { reactions: [{ emoji: "<img src=\"p.png\">", count: 2, mine: false }] })
            const chip = bar.children.find(c => c.contentItem !== undefined && c.contentItem !== null)
            verify(chip && chip.contentItem, "the chip")
            compare(chip.contentItem.textFormat, Text.PlainText)
            verify(chip.contentItem.text.indexOf("<img") === 0, "the markup is shown as it is")
        }

        function test_a_picture_address_in_a_message_is_never_loaded_by_qml() {
            const b = createTemporaryObject(bubble, parent, { sender: "Demo Zeta",
                text: "https://a.example.invalid/x.png https://c.example.invalid/y.gif https://b.example.invalid/page",
                sentAtMs: Date.now(), fromMe: false, pending: false, failed: false,
                externalUnlocked: true, linkPreviews: true, model: ({}) })
            verify(b)
            const walk = it => {
                if (!it) return 0
                let n = (it instanceof Image || it instanceof AnimatedImage) && String(it.source).indexOf("http") === 0 ? 1 : 0
                for (const c of (it.children || [])) n += walk(c)
                return n
            }
            compare(walk(b), 0, "no picture is fetched from the message's addresses")
        }
    }
}
