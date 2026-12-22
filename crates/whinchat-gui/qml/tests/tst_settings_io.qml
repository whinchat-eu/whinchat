import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 700; height: 900
    SettingsBackup { id: backup; width: 660; height: 880 }
    StatusSyncCard { id: sync; width: 600; model: ({ accountId: "corp:alpha", capPresence: true, syncOut: App.accountOf("corp:alpha") ? App.accountOf("corp:alpha").syncOut : false, syncIn: false }) }
    BackupPassphraseDialog { id: standalone; objectName: "standalone" }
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
            App.theme = "system"
            App.cancelImport()
            App.backupJson = JSON.stringify({ state: "idle", error: "", file: "", counts: { added: 0, changed: 0, removed: 0 },
                                              policyRefused: 0, items: [], canUndo: false })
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
        // Like `find`, also into popups, scroll views and their contents.
        function deep(item, name) {
            if (!item) return null
            if (item.objectName === name) return item
            const kids = []
            if (item.children) for (const c of item.children) kids.push(c)
            if (item.contentItem) kids.push(item.contentItem)
            if (item.contentChildren) for (const c of item.contentChildren) kids.push(c)
            for (const c of kids) {
                const r = deep(c, name)
                if (r) return r
            }
            return null
        }
        function popup(name) {
            return name === "exportPass" ? backup.exportDialog : backup.importDialog
        }
        function type(field, text) {
            field.forceActiveFocus()
            field.text = text
        }
        function exportEncryptedTo(path) {
            App.exportSettingsEncrypted(path, "x")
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

        // --- encrypted files
        function test_the_encrypted_export_button_asks_for_a_passphrase_twice() {
            const b = find(backup, "exportEncryptedButton")
            verify(b.visible)
            const d = popup("exportPass")
            verify(d)
            d.ask()
            tryVerify(() => d.opened)
            compare(deep(d, "passphraseAgain").visible, true)
            const ok = deep(d, "passOk")
            verify(!ok.enabled, "nothing typed yet")
            type(d.field, "short")
            compare(d.strength, 1)
            verify(!ok.enabled, "too short")
            type(d.field, "correct horse battery staple")
            verify(d.strength >= 2)
            verify(!ok.enabled, "not repeated yet")
            type(d.again, "correct horse battery stapl")
            verify(deep(d, "mismatch").visible)
            verify(!ok.enabled)
            type(d.again, "correct horse battery staple")
            verify(!deep(d, "mismatch").visible)
            verify(ok.enabled)
            d.close()
        }
        function test_the_export_dialog_hands_over_the_passphrase_once_and_forgets_it() {
            const d = popup("exportPass")
            d.ask()
            tryVerify(() => d.opened)
            type(d.field, "correct horse battery staple")
            type(d.again, "correct horse battery staple")
            let got = []
            const keep = pass => got.push(pass)
            d.passphraseChosen.connect(keep)
            press(deep(d, "passOk"))
            d.passphraseChosen.disconnect(keep)
            compare(got, ["correct horse battery staple"])
            compare(d.field.text, "", "cleared on close")
            compare(d.again.text, "")
            compare(JSON.parse(App.backupJson).state, "failed", "no target was chosen, so the write fails")
        }
        function test_a_weak_passphrase_is_refused_by_the_core_too() {
            App.exportSettingsEncrypted("/tmp/out.age", "short")
            const v = JSON.parse(App.backupJson)
            compare(v.state, "failed")
            compare(v.error, "weak-passphrase")
            compare(find(backup, "status").text, "The passphrase is too short. Use at least 12 characters.")
        }
        function test_an_encrypted_export_is_reported() {
            App.exportSettingsEncrypted("/tmp/out.age", "correct horse battery staple")
            compare(JSON.parse(App.backupJson).state, "exported-encrypted")
            compare(find(backup, "status").text, "Saved as out.age, protected by your passphrase.")
        }
        function test_an_encrypted_file_asks_for_its_passphrase_and_says_when_it_is_wrong() {
            App.previewImport("/tmp/in.age")
            const d = popup("importPass")
            tryVerify(() => d.opened)
            verify(!d.confirm)
            verify(!deep(d, "passphraseAgain").visible, "opening needs no repeat")
            verify(!deep(d, "error").visible)
            type(d.field, "not the passphrase")
            press(deep(d, "passOk"))
            tryVerify(() => d.opened && deep(d, "error").visible, 2000)
            compare(deep(d, "error").text, "The passphrase is wrong, or the file is damaged.")
            compare(d.field.text, "", "the wrong try is gone")
            verify(!find(backup, "preview").visible)
            type(d.field, "correct horse battery staple")
            press(deep(d, "passOk"))
            tryVerify(() => find(backup, "preview").visible)
            compare(find(backup, "facts").text, "Encrypted file · format version 1")
            verify(!d.opened)
        }
        function test_a_file_that_needs_much_memory_is_opened_only_when_allowed() {
            App.previewImport("/tmp/heavy.age")
            const d = popup("importPass")
            tryVerify(() => d.opened)
            const text = deep(d, "costText")
            verify(text.visible)
            compare(text.text, "Opening this file needs about 512 MiB of memory for a moment, more than files made by Whinchat. Only allow it if you trust where the file comes from.")
            type(d.field, "correct horse battery staple")
            verify(!deep(d, "passOk").enabled, "not before the memory is allowed")
            press(deep(d, "costAllow"))
            tryVerify(() => deep(d, "passOk").enabled)
            press(deep(d, "passOk"))
            tryVerify(() => find(backup, "preview").visible)
            verify(App.lastCostAgreed)
        }
        function test_a_normal_file_asks_nothing_about_memory() {
            App.previewImport("/tmp/in.age")
            const d = popup("importPass")
            tryVerify(() => d.opened)
            verify(!deep(d, "costText").visible)
            type(d.field, "correct horse battery staple")
            press(deep(d, "passOk"))
            tryVerify(() => find(backup, "preview").visible)
            verify(!App.lastCostAgreed)
        }
        function test_a_file_that_needs_more_than_a_gib_is_refused_before_the_passphrase() {
            App.previewImport("/tmp/huge.age")
            verify(!popup("importPass").opened)
            compare(find(backup, "status").text, "The file asks for too much memory to open (the limit is 1 GiB). It was not opened.")
        }
        function test_closing_the_passphrase_dialog_drops_the_waiting_file() {
            App.previewImport("/tmp/in.age")
            const d = popup("importPass")
            tryVerify(() => d.opened)
            press(deep(d, "passCancel"))
            tryVerify(() => !d.opened)
            compare(JSON.parse(App.backupJson).state, "idle")
            compare(App.pendingAge, "")
        }
        function test_the_preview_names_what_it_ignores_and_lets_parts_be_left_out() {
            App.previewImport("/tmp/in.json")
            compare(find(backup, "facts").text, "Plain file · format version 1")
            verify(find(backup, "unknown").visible)
            verify(findText(backup, "1 entries in the file are not known to this version and are ignored: file.futureThing"))
            const accounts = find(backup, "section-accounts")
            verify(accounts)
            verify(accounts.value)
            verify(findText(backup, "Accounts: Elsewhere (new, signed out)"))
            press(accounts)
            tryVerify(() => !findText(backup, "Accounts: Elsewhere (new, signed out)"))
            verify(!find(backup, "section-accounts").value)
            press(find(backup, "applyButton"))
            compare(App.theme, "dark")
            compare(App.placeholdersJson, "[]", "the accounts were left out")
        }
        function test_with_every_part_left_out_apply_is_off() {
            App.previewImport("/tmp/in.json")
            for (const n of ["settings", "areas", "accounts"])
                press(find(backup, "section-" + n))
            tryVerify(() => !find(backup, "applyButton").enabled)
            compare(App.theme, "system")
            App.cancelImport()
        }
        function test_an_unencrypted_export_is_still_offered_and_named() {
            compare(find(backup, "exportButton").text, "Export unencrypted…")
            compare(find(backup, "exportEncryptedButton").text, "Export encrypted…")
        }
        function test_the_passphrase_dialog_is_keyboard_operable() {
            const d = standalone
            d.confirm = true
            d.ask()
            tryVerify(() => d.opened)
            verify(d.field.activeFocus, "focus starts in the first field")
            let got = []
            const keep = pass => got.push(pass)
            d.passphraseChosen.connect(keep)
            keyClick(Qt.Key_A)
            verify(d.field.text === "a")
            d.field.text = "correct horse battery staple"
            keyClick(Qt.Key_Return)
            verify(d.again.activeFocus, "Enter moves on to the repeat")
            for (const ch of "correct horse battery staple")
                keyClick(ch)
            keyClick(Qt.Key_Return)
            d.passphraseChosen.disconnect(keep)
            compare(got, ["correct horse battery staple"])
            tryVerify(() => !d.opened)
            d.confirm = false
        }
    }
}
