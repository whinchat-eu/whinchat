import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"
import "../Emoji.js" as Emoji

// The built-in emoji list and the picker: categories, search in English and German, a
// restricted list for reactions, and keyboard use.
Item {
    width: 500; height: 500

    EmojiPicker { id: picker }
    SignalSpy { id: picked; target: picker; signalName: "picked" }

    TestCase {
        name: "Emoji"; when: windowShown
        function init() { App.language = "en"; App.init(); picked.clear(); picker.allowed = []; picker.category = "smileys" }
        function cleanup() { picker.close() }

        function test_the_list_has_categories_without_double_entries() {
            const ids = Emoji.ids()
            verify(ids.length >= 8)
            const seen = {}
            let total = 0
            for (const id of ids) {
                const list = Emoji.ofCategory(id)
                verify(list.length >= 20, id)
                for (const e of list) {
                    verify(!seen[e], "twice: " + e)
                    seen[e] = true
                    total++
                }
            }
            verify(total >= 400)
        }
        function test_search_finds_by_english_and_german_words() {
            verify(Emoji.search("thumbs").indexOf("\u{1F44D}") >= 0)
            verify(Emoji.search("daumen hoch").indexOf("\u{1F44D}") >= 0, "every word has to match")
            verify(Emoji.search("kaffee").indexOf("☕") >= 0)
            verify(Emoji.search("COFFEE").indexOf("☕") >= 0, "case does not matter")
            compare(Emoji.search("zzzzqq").length, 0)
            verify(Emoji.search("").length > 400, "no text lists everything")
            verify(Emoji.search("\u{1F44D}").indexOf("\u{1F44D}") >= 0, "an emoji finds itself")
        }
        function test_every_category_has_a_text() {
            for (const id of Emoji.ids())
                verify(App.tr("emoji-cat-" + id, App.revision) !== "emoji-cat-" + id, id)
        }
        function test_the_picker_searches_and_picks() {
            picker.open()
            tryVerify(() => picker.opened)
            compare(picker.shown.length, Emoji.ofCategory("smileys").length)
            picker.category = "food"
            verify(picker.shown.indexOf("\u{1F355}") >= 0)
            picker.pick("\u{1F355}")
            compare(picked.count, 1)
            compare(picked.signalArguments[0][0], "\u{1F355}")
            verify(!picker.opened, "picking closes the picker")
        }
        function test_typing_in_the_search_field_filters() {
            picker.open()
            tryVerify(() => picker.opened)
            keyClick("p"); keyClick("i"); keyClick("z"); keyClick("z"); keyClick("a")
            compare(picker.shown.length, 1)
            compare(picker.shown[0], "\u{1F355}")
            keyClick(Qt.Key_Down)
            verify(picker.grid.activeFocus, "Down moves into the grid")
            keyClick(Qt.Key_Return)
            compare(picked.count, 1)
        }
        function test_a_restricted_picker_offers_only_what_the_backend_accepts() {
            picker.allowed = ["\u{1F44D}", "❤️"]
            picker.open()
            tryVerify(() => picker.opened)
            compare(picker.shown.length, 2)
            verify(picker.restricted)
            keyClick(Qt.Key_Right)
            keyClick(Qt.Key_Return)
            compare(picked.signalArguments[0][0], "❤️")
        }
        function test_escape_closes_without_picking() {
            picker.open()
            tryVerify(() => picker.opened)
            keyClick(Qt.Key_Escape)
            tryVerify(() => !picker.opened)
            compare(picked.count, 0)
        }
    }
}
