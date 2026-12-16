import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 700; height: 900
    SettingsBackup { id: backup; width: 660; height: 880 }
    StatusSyncCard { id: sync; width: 600; model: ({ accountId: "corp:alpha", capPresence: true, syncOut: App.accountOf("corp:alpha") ? App.accountOf("corp:alpha").syncOut : false, syncIn: false }) }
    UpdateNotice { id: notice; width: 600 }
    UpdateSettings { id: updates; width: 600 }
    PlaceholderList { id: placeholders; width: 600 }

    TestCase {
        name: "SettingsIo"; when: windowShown
        function init() {
            App.language = "en"
            App.init()
            App.backupJson = JSON.stringify({ state: "idle", error: "", file: "", counts: { added: 0, changed: 0, removed: 0 },
                                              policyRefused: 0, items: [], canUndo: false })
            App.canUndo = false
            App.placeholdersJson = "[]"
            App.checkUpdates = false
            App.updateVersion = ""
        }
        function find(item, name) {
            for (const c of item.children) {
                if (c.objectName === name) return c
                const r = find(c, name)
                if (r) return r
            }
            return null
        }
        function findText(item, text) {
            for (const c of item.children) {
                if (c.text === text) return c
                const r = findText(c, text)
                if (r) return r
            }
            return null
        }
        function press(button) {
            verify(button)
            button.forceActiveFocus()
            keyClick(Qt.Key_Space)
        }

        function test_idle_shows_the_two_buttons_and_no_preview_or_undo() {
            verify(find(backup, "exportButton").visible)
            verify(find(backup, "importButton").visible)
            verify(!find(backup, "preview").visible)
            verify(!find(backup, "undoButton").visible)
        }
        function test_preview_applies_only_on_apply_and_can_be_undone() {
            App.previewImport("/tmp/in.json")
            verify(find(backup, "preview").visible)
            verify(findText(backup, "Changed"))
            verify(findText(backup, "Added"))
            verify(findText(backup, "Removed"))
            verify(findText(backup, "Settings: Theme: system → dark"))
            verify(findText(backup, "Areas: Garden"))
            verify(findText(backup, "Accounts: Elsewhere (new, signed out)"))
            verify(findText(backup, "Import from in.json"))
            compare(App.theme, "system", "nothing changes before Apply")
            press(find(backup, "applyButton"))
            compare(JSON.parse(App.backupJson).state, "applied")
            compare(App.theme, "dark")
            verify(!find(backup, "preview").visible)
            verify(find(backup, "undoButton").visible)
            press(find(backup, "undoButton"))
            compare(App.theme, "system")
            compare(JSON.parse(App.backupJson).state, "undone")
            verify(!find(backup, "undoButton").visible)
        }
        function test_cancel_changes_nothing() {
            App.previewImport("/tmp/in.json")
            press(find(backup, "cancelButton"))
            compare(JSON.parse(App.backupJson).state, "idle")
            compare(App.theme, "system")
            verify(!find(backup, "preview").visible)
        }
        function test_a_refused_file_says_why() {
            App.previewImport("/tmp/bad.json")
            verify(!find(backup, "preview").visible)
            compare(find(backup, "status").text, "This is not a Whinchat settings file.")
        }
        function test_status_sync_switches_are_off_and_set_the_account() {
            const a = App.accountOf("corp:alpha")
            compare(a.syncOut, false)
            compare(a.syncIn, false)
            let switches = []
            const walk = item => { for (const c of item.children) { if (c instanceof SwitchRow) switches.push(c); walk(c) } }
            walk(sync)
            compare(switches.length, 2)
            verify(!switches[0].checked && !switches[1].checked)
            compare(switches[0].label, "Share my status with other accounts")
            compare(switches[1].label, "Follow the status of other accounts")
            switches[0].forceActiveFocus()
            keyClick(Qt.Key_Space)
            compare(App.accountOf("corp:alpha").syncOut, true)
            compare(App.accountOf("corp:alpha").syncIn, false)
        }
        function test_the_update_notice_names_the_version_and_can_be_dismissed() {
            verify(!notice.visible)
            App.setCheckUpdates(true)
            verify(notice.visible)
            verify(findText(notice, "Version 0.2.0 is available"))
            let close = null
            const walk = item => { for (const c of item.children) { if (c instanceof IconButton) close = c; walk(c) } }
            walk(notice)
            press(close)
            verify(!notice.visible)
        }
        function test_the_update_check_is_off_until_switched_on() {
            compare(App.checkUpdates, false)
            let sw = null
            const walk = item => { for (const c of item.children) { if (c instanceof SwitchRow) sw = c; walk(c) } }
            walk(updates)
            verify(!sw.checked)
            press(sw)
            compare(App.checkUpdates, true)
        }
        function test_a_placeholder_offers_sign_in_and_remove() {
            verify(!placeholders.visible)
            App.placeholdersJson = JSON.stringify([{ id: "talk:ph", backend: "talk", label: "Elsewhere", color: "#8A3B9E", abbr: "EW", server: null, area: null }])
            verify(placeholders.visible)
            verify(findText(placeholders, "Elsewhere"))
            const signIn = findText(placeholders, "Sign in")
            verify(signIn)
            press(findText(placeholders, "Remove"))
            compare(App.placeholdersJson, "[]")
        }
    }
}
