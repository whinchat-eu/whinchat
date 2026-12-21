import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Verifying other people, the people list with the state of their keys, and the key backup.
Item {
    id: scene
    width: 800; height: 700
    VerifyDialog { id: dlg }
    MembersDialog { id: members }
    KeyBackupDialog { id: backup }
    Component {
        id: detailComponent
        AccountDetail {
            width: 560
            model: ({ accountId: "matrix:alpha", label: "Demo Matrix", name: "Demo Matrix", abbr: "DM", color: "#3A6593", areaId: "",
                      level: "e2e", state: "connected", errorText: "", allowUnprotected: false, capPresence: false, capVerification: true,
                      capKeyBackup: true, syncOut: false, syncIn: false, processState: "", processText: "", processTip: "",
                      processRestarts: 0, sandboxSummary: "" })
        }
    }

    TestCase {
        name: "Keys"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            App.verifyCalls = []; App.keyCalls = []; App.recoveryKeyOnce = ""
            App.verifyEmit("idle"); App.membersEmit("idle"); App.keyBackupEmit("idle")
            dlg.close(); members.close(); backup.close()
        }
        function cleanup() { dlg.close(); members.close(); backup.close() }
        function findButton(root, text) {
            for (const c of root.contentItem.children) {
                if (c instanceof AppButton && c.text === text && c.visible) return c
                const r = findIn(c, text)
                if (r) return r
            }
            return null
        }
        function findIn(item, text) {
            for (const c of item.children) {
                if (c instanceof AppButton && c.text === text && c.visible) return c
                const r = findIn(c, text)
                if (r) return r
            }
            return null
        }
        function texts(root) {
            const out = []
            const walk = it => { for (const c of it.children) { if (c instanceof Text && c.visible) out.push(c.text); walk(c) } }
            walk(root.contentItem)
            return out.join("|")
        }
        function press(button) {
            verify(button)
            button.forceActiveFocus()
            keyClick(Qt.Key_Space)
        }

        // ---- verifying a person ----
        function test_a_person_is_verified_by_the_persons_own_click() {
            dlg.show("matrix:alpha", "@bob:example.invalid")
            tryCompare(dlg, "opened", true)
            verify(texts(dlg).indexOf("Compare the emoji with @bob:example.invalid") >= 0)
            verify(texts(dlg).indexOf("Open this account on your other device") < 0, "not the text about devices")
            compare(App.verifyCalls.length, 0, "opening asks nothing")
            press(findButton(dlg, "Start verification"))
            compare(App.verifyCalls.join(), "start matrix:alpha @bob:example.invalid")
            tryCompare(dlg, "phase", "waiting")
            verify(texts(dlg).indexOf("Waiting for @bob:example.invalid to accept") >= 0)
        }
        function test_an_incoming_request_waits_for_accept_or_decline() {
            App.verifyEmit("requested", { account: "matrix:alpha", with: "@bob:example.invalid" })
            dlg.show("matrix:alpha", "@bob:example.invalid")
            tryCompare(dlg, "opened", true)
            verify(texts(dlg).indexOf("@bob:example.invalid asked to verify your keys") >= 0)
            compare(App.verifyCalls.length, 0, "nothing is accepted for the person")
            verify(findButton(dlg, "Accept request"))
            press(findButton(dlg, "Decline"))
            compare(App.verifyCalls.join(), "cancel matrix:alpha")
        }
        function test_the_emoji_name_the_person_and_need_both_answers() {
            dlg.show("matrix:alpha", "@bob:example.invalid")
            tryCompare(dlg, "opened", true)
            App.verifyEmit("emojis", { account: "matrix:alpha", with: "@bob:example.invalid", emojis: [{ symbol: "🐶", description: "Dog" }] })
            tryCompare(dlg, "phase", "emojis")
            verify(texts(dlg).indexOf("the ones @bob:example.invalid sees") >= 0)
            verify(findButton(dlg, "They match") && findButton(dlg, "They do not match"))
            press(findButton(dlg, "They match"))
            compare(App.verifyCalls.join(), "confirm matrix:alpha true")
            App.verifyEmit("done", { account: "matrix:alpha", with: "@bob:example.invalid" })
            verify(texts(dlg).indexOf("The keys of @bob:example.invalid are now trusted") >= 0)
        }
        function test_the_flow_of_another_person_is_not_shown() {
            App.verifyEmit("emojis", { account: "matrix:alpha", with: "@carol:example.invalid", emojis: [{ symbol: "🐶", description: "Dog" }] })
            dlg.show("matrix:alpha", "@bob:example.invalid")
            tryCompare(dlg, "opened", true)
            compare(dlg.phase, "idle")
            verify(!findButton(dlg, "They match"))
            // The device dialog of the same account does not show it either.
            dlg.close()
            dlg.show("matrix:alpha")
            tryCompare(dlg, "opened", true)
            compare(dlg.phase, "idle")
        }

        // ---- the people list ----
        function ready(list) {
            App.membersEmit("ready", { account: "matrix:alpha", conversation: "!r:example.invalid", members: list })
        }
        function test_the_people_show_their_state_and_unverified_ones_can_be_verified() {
            members.show("matrix:alpha", "!r:example.invalid")
            tryCompare(members, "opened", true)
            compare(App.keyCalls.join(), "members matrix:alpha !r:example.invalid")
            verify(texts(members).indexOf("Loading the people") >= 0)
            ready([
                { id: "@bob:example.invalid", name: "Demo Bob", detail: "@bob:example.invalid", verification: "unverified" },
                { id: "@carol:example.invalid", name: "Demo Carol", detail: "@carol:example.invalid", verification: "verified" }
            ])
            tryCompare(members, "phase", "ready")
            const t = texts(members)
            verify(t.indexOf("Demo Bob") >= 0 && t.indexOf("Keys not verified") >= 0)
            verify(t.indexOf("Demo Carol") >= 0 && t.indexOf("Keys verified") >= 0)
            // One verify button: the verified person has none.
            let asked = []
            members.verifyRequested.connect((a, p) => asked.push(a + " " + p))
            const walk = it => { let n = 0; for (const c of it.children) { if (c instanceof AppButton && c.text === "Verify" && c.visible) n++; n += walk(c) } return n }
            compare(walk(members.contentItem), 1)
            press(findButton(members, "Verify"))
            compare(asked.join(), "matrix:alpha @bob:example.invalid")
        }
        function test_a_conversation_without_encryption_offers_no_verification() {
            members.show("matrix:alpha", "!r:example.invalid")
            tryCompare(members, "opened", true)
            ready([{ id: "@bob:example.invalid", name: "Demo Bob", detail: "", verification: "notApplicable" }])
            tryCompare(members, "phase", "ready")
            verify(texts(members).indexOf("not end-to-end encrypted") >= 0)
            verify(!findButton(members, "Verify"))
        }
        function test_the_answer_for_another_conversation_is_not_shown() {
            App.membersEmit("ready", { account: "matrix:alpha", conversation: "!other:example.invalid",
                                       members: [{ id: "@x:example.invalid", name: "Demo X", detail: "", verification: "unverified" }] })
            members.show("matrix:alpha", "!r:example.invalid")
            tryCompare(members, "opened", true)
            verify(texts(members).indexOf("Demo X") < 0)
        }
        function test_a_failed_load_and_an_empty_list_are_said() {
            members.show("matrix:alpha", "!r:example.invalid")
            tryCompare(members, "opened", true)
            App.membersEmit("failed", { account: "matrix:alpha", conversation: "!r:example.invalid", error: "This is not supported." })
            verify(texts(members).indexOf("could not be loaded") >= 0 && texts(members).indexOf("This is not supported.") >= 0)
            ready([])
            verify(texts(members).indexOf("No other people") >= 0)
        }
        function test_closing_the_list_tells_the_core() {
            members.show("matrix:alpha", "!r:example.invalid")
            tryCompare(members, "opened", true)
            members.close()
            tryCompare(members, "opened", false)
            verify(App.keyCalls.indexOf("members-close") >= 0)
        }

        // ---- the key backup ----
        function test_setting_up_the_backup_asks_first_and_shows_the_key_once() {
            backup.show("matrix:alpha", "enable")
            tryCompare(backup, "opened", true)
            verify(texts(backup).indexOf("shown once") >= 0)
            compare(App.keyCalls.indexOf("backup-enable matrix:alpha"), -1, "opening sets nothing up")
            press(findButton(backup, "Set up key backup"))
            verify(App.keyCalls.indexOf("backup-enable matrix:alpha") >= 0)
            // The core has the key; the dialog takes it, once.
            App.recoveryKeyOnce = "EsTc DEMO 0000 1111"
            App.keyBackupEmit("enabled", { account: "matrix:alpha", keyWaiting: true })
            tryCompare(backup, "mode", "key")
            compare(backup.shownKey, "EsTc DEMO 0000 1111")
            verify(texts(backup).indexOf("EsTc DEMO 0000 1111") >= 0)
            compare(App.recoveryKeyOnce, "", "the core does not hold it any more")
            // No way to copy it, and no stray click or Escape closes it.
            verify(!findIn(backup.contentItem, "Copy") && !findIn(backup.contentItem, "Copy to clipboard"))
            compare(backup.closePolicy, Popup.NoAutoClose)
            compare(backup.showClose, false)
            press(findButton(backup, "I have saved the key"))
            tryCompare(backup, "opened", false)
            compare(backup.shownKey, "", "gone with the dialog")
            verify(App.keyCalls.indexOf("backup-close") >= 0)
            compare(App.takeRecoveryKey("matrix:alpha"), "")
        }
        function test_the_backup_is_restored_with_a_typed_key_that_is_not_kept() {
            backup.show("matrix:alpha", "restore")
            tryCompare(backup, "opened", true)
            const field = (function find(it) { for (const c of it.children) { if (c instanceof InputField) return c; const r = find(c); if (r) return r } return null })(backup.contentItem)
            verify(field)
            compare(field.echoMode, TextInput.Password, "typed, not shown")
            verify(!findButton(backup, "Restore") || !findButton(backup, "Restore").enabled, "nothing to restore yet")
            field.text = "EsTc DEMO 0000 1111"
            press(findButton(backup, "Restore"))
            compare(App.keyCalls.filter(c => c.indexOf("backup-restore") === 0).join(), "backup-restore matrix:alpha 19")
            compare(field.text, "", "the field is emptied at once")
            App.keyBackupEmit("enabled", { account: "matrix:alpha", restored: true })
            verify(texts(backup).indexOf("The keys were restored") >= 0)
            App.keyBackupEmit("incomplete", { account: "matrix:alpha", error: "The server refused the request." })
            verify(texts(backup).indexOf("The server refused the request.") >= 0)
        }

        // ---- account settings ----
        function walkFind(pred, item) { for (const c of item.children) { if (pred(c)) return c; const r = walkFind(pred, c); if (r) return r } return null }
        function test_the_settings_show_the_state_and_offer_only_what_fits() {
            const d = createTemporaryObject(detailComponent, scene)
            verify(d)
            verify(App.keyCalls.indexOf("backup-refresh matrix:alpha") >= 0, "the state is asked when the page opens")
            const btn = text => walkFind(c => c instanceof AppButton && c.text === text && c.visible, d)
            const say = text => walkFind(c => c instanceof Text && c.visible && c.text.indexOf(text) === 0, d)
            verify(say("Checking"))
            App.keyBackupEmit("disabled", { account: "matrix:alpha" })
            verify(say("Off. No keys are backed up."))
            verify(btn("Set up key backup") && !btn("Restore with recovery key"))
            App.keyBackupEmit("incomplete", { account: "matrix:alpha" })
            verify(btn("Restore with recovery key") && !btn("Set up key backup"))
            App.keyBackupEmit("enabled", { account: "matrix:alpha" })
            verify(say("On. This device can read the backup."))
            verify(!btn("Set up key backup") && !btn("Restore with recovery key"))
            // The state of another account is not this account's.
            App.keyBackupEmit("disabled", { account: "matrix:beta" })
            verify(say("Checking"))
        }
        function test_a_backend_without_key_backup_shows_nothing_about_it() {
            const d = createTemporaryObject(detailComponent, scene, { model: ({ accountId: "talk:alpha", label: "Demo Talk", name: "Demo Talk", abbr: "DT", color: "#3A6593", areaId: "",
                      level: "e2e", state: "connected", errorText: "", allowUnprotected: false, capPresence: false, capVerification: false,
                      capKeyBackup: false, syncOut: false, syncIn: false, processState: "", processText: "", processTip: "",
                      processRestarts: 0, sandboxSummary: "" }) })
            verify(d)
            verify(!walkFind(c => c instanceof Text && c.visible && c.text === "Key backup", d))
            compare(App.keyCalls.indexOf("backup-refresh talk:alpha"), -1)
        }
    }
}
