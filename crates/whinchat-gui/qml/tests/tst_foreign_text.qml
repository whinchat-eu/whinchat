import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Text that another person or a server chose is shown as text, never as Qt rich text: rich
// text loads `<img src>` from any server (an address leak without a click), and an `<img>` in
// a menu entry ends the program on Qt 6.12.
Item {
    width: 800; height: 600

    Component { id: reactionBar; ReactionBar { width: 300 } }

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
    }
}
