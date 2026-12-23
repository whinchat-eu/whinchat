import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The built-in manual in the real Main.qml (with the mock App): opened from the help and the
// general settings, contents and text, a search that marks and counts its hits, the keys
// (Enter, Shift+Enter, Down, Up, Right, Ctrl+F, Esc), names for screen readers and a small window.
Item {
    width: 1000; height: 700
    Main { id: win; visible: true }

    TestCase {
        name: "Manual"; when: windowShown
        readonly property var dlg: win.manualItem
        function activate() {
            win.requestActivate()
            tryVerify(() => win.active, 2000)
        }
        function init() {
            App.language = "en"; App.load("en"); App.init()
            App.setUi("firstStartDone", "true")
            Privacy.locked = false
            win.wizardItem.active = false
            win.closePopups()
            win.width = 1000; win.height = 700
            dlg.field.text = ""
            dlg.show(0)
            wait(20)
        }
        function cleanup() { win.closePopups() }
        function find(root, name) {
            let hit = null
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it) || hit) return
                seen.add(it)
                if (it.objectName === name && it.visible) { hit = it; return }
                for (const key of ["children", "data"]) {
                    const kids = it[key]
                    if (kids && typeof kids.length === "number")
                        for (let i = 0; i < kids.length; i++) walk(kids[i])
                }
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return hit
        }
        function all(root, name) {
            const out = []
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                if (it.objectName === name && it.visible) out.push(it)
                for (const key of ["children", "data"]) {
                    const kids = it[key]
                    if (kids && typeof kids.length === "number")
                        for (let i = 0; i < kids.length; i++) walk(kids[i])
                }
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return out
        }
        function openIt() {
            activate()
            win.openManual()
            tryVerify(() => dlg.opened, 1000)
            tryVerify(() => dlg.field.activeFocus, 1000)
        }

        function test_the_help_and_the_settings_open_the_manual() {
            win.openHelp()
            tryVerify(() => win.helpItem.visible, 1000)
            const b = find(win.helpItem.contentItem, "helpManual")
            verify(b && b.text.length > 0)
            b.clicked()
            tryVerify(() => dlg.visible && !win.helpItem.visible, 1000)
            verify(win.modalOpen, "the shortcuts of the window rest")
            win.closePopups()
            win.openSettings("general")
            tryVerify(() => win.modalOpen)
            const s = find(win, "settingsManual")
            verify(s)
            s.clicked()
            tryVerify(() => dlg.visible, 1000)
        }
        function test_contents_list_every_section_and_the_first_is_shown() {
            openIt()
            compare(dlg.sections.length, 3)
            compare(dlg.contents.count, 3)
            compare(dlg.current, 0)
            compare(all(dlg.reader, "manualBlock").length, 2)
            verify(!find(dlg.contentItem, "manualCount"), "no count without a search")
        }
        function test_a_search_counts_marks_and_filters_the_contents() {
            openIt()
            keyClick(Qt.Key_N); keyClick(Qt.Key_E); keyClick(Qt.Key_W)
            tryCompare(dlg, "query", "new")
            compare(dlg.totalHits, 2, "two blocks of Calls")
            compare(dlg.contents.count, 1, "only the section with hits")
            compare(dlg.current, 1, "the first hit is shown")
            const blocks = all(dlg.reader, "manualBlock")
            verify(blocks[0].modelData.html.indexOf("<span style=\"background-color:") >= 0)
            compare(find(dlg.contentItem, "manualCount").text, "2 hits in 1 section")
            dlg.field.text = "zzz"
            compare(dlg.totalHits, 0)
            compare(find(dlg.contentItem, "manualCount").text, App.tr("manual-no-hits"))
            verify(!find(dlg.contentItem, "manualNext").enabled)
            // One letter marks nothing and shows every section.
            dlg.field.text = "a"
            verify(!dlg.searching)
            compare(dlg.contents.count, 3)
        }
        function test_enter_and_shift_enter_walk_the_hits_across_sections() {
            openIt()
            dlg.field.text = "the"
            // "…for the help." (first section), "The ring sound…" (Calls), "…with the owner." (Keys).
            compare(dlg.totalHits, 3)
            // The first hit is chosen (and scrolled into view) while typing, not after Enter.
            compare(dlg.current, 0); compare(dlg.hitBlock, 1)
            keyClick(Qt.Key_Return)
            compare(dlg.current, 1); compare(dlg.hitBlock, 1)
            keyClick(Qt.Key_Enter)
            compare(dlg.current, 2); compare(dlg.hitBlock, 0)
            keyClick(Qt.Key_Return)
            compare(dlg.current, 0, "it wraps round")
            keyClick(Qt.Key_Return, Qt.ShiftModifier)
            compare(dlg.current, 2)
            keyClick(Qt.Key_F3, Qt.ShiftModifier)
            compare(dlg.current, 1)
            find(dlg.contentItem, "manualNext").clicked()
            compare(dlg.current, 2)
        }
        function test_the_keys_move_between_search_contents_and_text() {
            openIt()
            keyClick(Qt.Key_Down)
            verify(dlg.contents.activeFocus, "Down goes to the contents")
            keyClick(Qt.Key_Down)
            compare(dlg.current, 1)
            keyClick(Qt.Key_Down); keyClick(Qt.Key_Down)
            compare(dlg.current, 2, "it stops at the end")
            keyClick(Qt.Key_Up)
            compare(dlg.current, 1)
            keyClick(Qt.Key_Right)
            verify(dlg.reader.activeFocus, "Right goes to the text")
            keyClick(Qt.Key_Left)
            verify(dlg.contents.activeFocus)
            keyClick(Qt.Key_Tab)
            verify(dlg.reader.activeFocus, "Tab goes on to the text")
            keyClick(Qt.Key_F, Qt.ControlModifier)
            verify(dlg.field.activeFocus, "Ctrl+F comes back to the search")
            keyClick(Qt.Key_Escape)
            tryVerify(() => !dlg.visible, 1000)
        }
        function test_names_and_roles_for_screen_readers() {
            openIt()
            compare(dlg.contentItem.Accessible.role, Accessible.Dialog)
            compare(dlg.field.Accessible.name, App.tr("manual-search"))
            verify(dlg.field.Accessible.description.length > 0)
            compare(dlg.contents.Accessible.name, App.tr("manual-contents"))
            compare(dlg.reader.Accessible.role, Accessible.Document)
            compare(dlg.reader.Accessible.name, "User manual")
            const b = all(dlg.reader, "manualBlock")[1]
            compare(b.Accessible.name, "Press F1 for the help.")
            for (const n of ["manualPrev", "manualNext", "manualClose"])
                verify(find(dlg.contentItem, n).Accessible.name.length > 0, n)
            dlg.field.text = "call"
            const entry = all(dlg.contents, "manualEntry")[0]
            verify(entry.Accessible.name.indexOf("hit") > 0, entry.Accessible.name)
        }
        function test_a_small_window_puts_the_contents_above_the_text_in_german() {
            win.width = 360; win.height = 600
            App.setLanguage("de")
            openIt()
            tryVerify(() => dlg.narrow, 1000, "narrow: " + dlg.width)
            verify(dlg.width <= 360)
            const toc = dlg.contents, text = dlg.reader
            verify(toc.y + toc.height <= text.y + 1, "the contents above the text")
            verify(text.height >= 100, "room for the text: " + text.height)
            for (const n of ["manualSearch", "manualNext", "manualClose"]) {
                const it = find(dlg.contentItem, n)
                const p = it.mapToItem(dlg.contentItem, 0, 0)
                verify(p.x >= 0 && p.x + it.width <= dlg.contentItem.width + 1, n + " stays inside")
            }
            compare(dlg.title, "Handbuch")
            App.setLanguage("en")
        }
    }
}
