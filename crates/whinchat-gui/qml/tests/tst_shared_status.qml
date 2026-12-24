import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The status for several accounts: greyed out accounts with the reason, the choice by keyboard,
// the entries in the status menu and the command palette, and the label while it runs.
Item {
    width: 900; height: 1200
    SharedStatusDialog { id: dlg }
    PresenceMenu { id: presence }
    FocusMenu { id: focusMenu; y: 60 }
    SettingsFocus { id: focusPage; y: 120; width: 800; height: 600 }
    Main { id: win; visible: false }

    SignalSpy { id: sharedSpy; target: presence; signalName: "sharedRequested" }

    TestCase {
        name: "SharedStatus"; when: windowShown

        function init() {
            App.language = "en"
            App.init()
            Focus.end()
            Focus.calls = []
            dlg.close()
            win.closePopups()
            sharedSpy.clear()
            wait(30)
        }
        function all(root, pred) {
            const out = []
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                if (pred(it)) out.push(it)
                for (const c of (it.children || [])) walk(c)
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return out
        }
        function peer(id) { return all(dlg.contentItem, it => it.objectName === "peer-" + id)[0] }
        function choice(label) { return all(dlg.contentItem, it => it instanceof ChoiceButton && it.label === label)[0] }
        function shares() { return Focus.calls.filter(c => c.name === "share") }
        function opened() {
            dlg.start()
            tryVerify(() => dlg.opened)
        }

        function test_an_account_without_a_status_is_greyed_out_with_the_reason() {
            opened()
            const tg = peer("telegram:demo")
            verify(tg)
            verify(!tg.enabled)
            verify(!tg.checked)
            compare(tg.hint, App.tr("focus-result-skipped-capability", 0))
            compare(tg.Accessible.description, tg.hint)
            const label = all(tg.contentItem, it => it instanceof Txt && it.text === tg.label)[0]
            compare(label.color, Theme.muted)
            // The others are chosen at the start and can be switched off.
            verify(peer("corp:demo").enabled && peer("corp:demo").checked)
            verify(peer("selfhosted:demo").checked)
        }
        function test_the_status_is_chosen_and_set_by_keyboard() {
            opened()
            // The dialog opens on "Set status": Enter would take the defaults.
            const set = all(dlg.contentItem, it => it instanceof AppButton && it.text === App.tr("shared-status-set", 0))[0]
            tryVerify(() => set.activeFocus)
            const dnd = choice(App.tr("presence-dnd", 0))
            dnd.forceActiveFocus()
            keyClick(Qt.Key_Return)
            compare(dlg.presence, "dnd")
            const until = choice(App.tr("shared-status-until-tomorrow", 0))
            until.forceActiveFocus()
            keyClick(Qt.Key_Space)
            compare(dlg.until, "tomorrow")
            // Club is switched off with the space bar.
            peer("selfhosted:demo").forceActiveFocus()
            keyClick(Qt.Key_Space)
            verify(!peer("selfhosted:demo").checked)
            // Back on "Set status", Enter sets it.
            set.forceActiveFocus()
            keyClick(Qt.Key_Return)
            compare(shares().length, 1)
            compare(shares()[0].args[0], "dnd")
            compare(JSON.parse(shares()[0].args[1]), ["corp:demo"])
            compare(shares()[0].args[2], "tomorrow")
            tryVerify(() => !dlg.visible)
        }
        function test_without_a_chosen_account_nothing_can_be_set() {
            opened()
            for (const id of ["corp:demo", "selfhosted:demo"]) {
                peer(id).forceActiveFocus()
                keyClick(Qt.Key_Space)
            }
            const set = all(dlg.contentItem, it => it instanceof AppButton && it.text === App.tr("shared-status-set", 0))[0]
            verify(!set.enabled)
            dlg.apply()
            compare(shares().length, 0)
        }
        function test_escape_closes_without_setting() {
            opened()
            keyClick(Qt.Key_Escape)
            tryVerify(() => !dlg.visible)
            compare(shares().length, 0)
        }
        function test_a_running_profile_is_named_as_the_one_that_ends() {
            Focus.start("work", 0)
            opened()
            const note = all(dlg.contentItem, it => it.objectName === "replaces")[0]
            verify(note.visible)
            verify(note.text.indexOf("Deep work") >= 0, note.text)
        }
        function test_the_focus_menu_shows_the_status_and_its_end() {
            Focus.share("dnd", JSON.stringify(["corp:demo"]), "1h")
            verify(focusMenu.shared)
            verify(focusMenu.label.indexOf(App.tr("presence-dnd", 0)) > 0, focusMenu.label)
            verify(focusMenu.label.indexOf("until") > 0, focusMenu.label)
            // The settings page names it the same way, with its own end button.
            const label = all(focusPage, it => it instanceof Txt && it.visible && it.text === focusMenu.label)
            compare(label.length, 1)
            verify(all(focusPage, it => it instanceof AppButton && it.visible && it.text === App.tr("shared-status-end", 0)).length === 1)
            Focus.end()
            verify(!focusMenu.shared)
        }
        function test_the_status_menu_and_the_palette_open_it() {
            presence.openMenu()
            tryVerify(() => presence.menu.opened)
            const item = presence.menu.itemAt(presence.menu.count - 1)
            compare(item.objectName, "sharedStatusItem")
            compare(item.text, App.tr("shared-status-menu", 0))
            item.triggered()
            compare(sharedSpy.count, 1)
            presence.closeMenu()
            // The palette's action opens the dialog of the main window.
            Quick.uiActionJson = JSON.stringify({ n: 1000, action: "shared-status", arg: "" })
            tryVerify(() => win.sharedStatusDialog.visible)
            verify(win.modalOpen)
            Privacy.locked = true
            tryVerify(() => !win.sharedStatusDialog.visible)
            Privacy.locked = false
        }
    }
}
