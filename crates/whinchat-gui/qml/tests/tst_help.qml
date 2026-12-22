import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"
import "../PanicKeys.js" as PanicKeys

// The offline help in the real Main.qml (with the mock App): F1 and the rail button open it, it
// rests under other dialogs, it explains the padlocks of messages and calls in the same words as
// the padlocks, lists "What's new", and links the shortcuts and the setup assistant.
Item {
    width: 1000; height: 700
    Main { id: win; visible: true }

    TestCase {
        name: "Help"; when: windowShown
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
            if (!hit) walk(win.contentItem.parent)
            return hit
        }
        function count(name) {
            let n = 0
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                if (it.objectName === name && it.visible) n++
                for (const key of ["children", "data"]) {
                    const kids = it[key]
                    if (kids && typeof kids.length === "number")
                        for (let i = 0; i < kids.length; i++) walk(kids[i])
                }
                if (it.contentItem) walk(it.contentItem)
            }
            walk(win.helpItem.contentItem)
            return n
        }

        function test_f1_opens_the_help_and_the_window_rests() {
            activate()
            verify(!win.helpItem.visible)
            keyClick(Qt.Key_F1)
            tryVerify(() => win.helpItem.visible, 1000)
            verify(win.modalOpen)
            compare(win.helpItem.title, "Help")
        }
        function test_f1_rests_under_another_dialog() {
            activate()
            win.openSettings("general")
            tryVerify(() => win.modalOpen)
            keyClick(Qt.Key_F1)
            wait(100)
            verify(!win.helpItem.visible, "a dialog is open: the key rests like the others")
        }
        function test_the_rail_button_opens_the_help() {
            const b = find(win, "helpButton")
            verify(b, "the button is in the rail")
            verify(b.Accessible.name.length > 0)
            b.clicked()
            tryVerify(() => win.helpItem.visible, 1000)
        }
        function test_the_general_settings_have_a_help_button() {
            win.openSettings("general")
            tryVerify(() => win.modalOpen)
            const b = find(win, "settingsHelp")
            verify(b)
            b.clicked()
            tryVerify(() => win.helpItem.visible, 1000)
        }
        function test_f1_is_never_the_panic_key_nor_the_push_to_talk_key() {
            verify(PanicKeys.isReserved("F1"))
            verify(!PanicKeys.isReserved("F9"))
            // The keys of the calls keep their meaning.
            for (const k of ["Ctrl+Alt+A", "Ctrl+Alt+D", "Ctrl+Alt+H", "Ctrl+Alt+M", "Ctrl+Alt+V"])
                verify(PanicKeys.isReserved(k), k)
        }
        function test_the_padlocks_of_messages_and_calls_are_explained_in_the_words_of_the_padlocks() {
            win.openHelp()
            tryVerify(() => win.helpItem.visible, 1000)
            for (const level of ["unprotected", "encrypted", "e2e", "quantum"]) {
                const row = find(win.helpItem.contentItem, "helpLevel-" + level)
                verify(row, level)
                compare(row.Accessible.name, App.tr("level-" + level) + ". " + App.tr("level-" + level + "-hint"))
            }
            for (const level of ["none", "transport", "e2e"]) {
                const row = find(win.helpItem.contentItem, "helpCallLevel-" + level)
                verify(row, level)
                compare(row.Accessible.name, App.tr("call-security-" + level) + ". " + App.tr("call-security-" + level + "-hint"))
            }
            // The call that is only encrypted to the server says so: the service can listen in.
            verify(App.tr("call-security-transport-hint").indexOf("can listen in") >= 0)
        }
        function test_whats_new_lists_the_built_in_items() {
            win.openHelp()
            tryVerify(() => win.helpItem.visible, 1000)
            compare(count("helpNews"), 2)
        }
        function test_the_shortcut_overview_is_linked_and_the_setup_can_be_run_again() {
            win.openHelp()
            tryVerify(() => win.helpItem.visible, 1000)
            find(win.helpItem.contentItem, "helpShortcuts").clicked()
            tryVerify(() => !win.helpItem.visible, 1000)
            verify(win.modalOpen, "the shortcut list is open")
            win.closePopups()
            win.openHelp()
            tryVerify(() => win.helpItem.visible, 1000)
            find(win.helpItem.contentItem, "helpSetup").clicked()
            tryVerify(() => !win.helpItem.visible, 1000)
            verify(win.wizardItem.shown)
        }
        function test_the_help_closes_with_escape_and_in_the_german_ui_it_is_german() {
            activate()
            App.setLanguage("de")
            win.openHelp()
            tryVerify(() => win.helpItem.visible, 1000)
            compare(win.helpItem.title, "Hilfe")
            keyClick(Qt.Key_Escape)
            tryVerify(() => !win.helpItem.visible, 1000)
            App.setLanguage("en")
        }
        // The call padlock "Bis zum Server verschlüsselt, nicht Ende-zu-Ende" was one line wider
        // than a 360 px window and pushed every text of the help past the right edge.
        function test_nothing_runs_out_of_a_small_window_in_german() {
            win.width = 360; win.height = 600
            App.setLanguage("de")
            win.openHelp()
            tryVerify(() => win.helpItem.opened && win.helpItem.width <= 360, 1000)
            wait(50)
            const box = win.helpItem.contentItem
            const walk = it => {
                if (!it || !it.visible || it.width <= 0) return
                const p = it.mapToItem(box, 0, 0)
                verify(p.x + it.width <= box.width + 1, "inside: " + it + " " + (it.text || it.objectName))
                for (let i = 0; i < it.children.length; i++) walk(it.children[i])
            }
            walk(box)
            App.setLanguage("en")
            win.width = 1000; win.height = 700
        }
        function test_buttons_and_headings_have_names_for_screen_readers() {
            win.openHelp()
            tryVerify(() => win.helpItem.visible, 1000)
            for (const n of ["helpShortcuts", "helpSetup"])
                verify(find(win.helpItem.contentItem, n).text.length > 0, n)
        }
    }
}
