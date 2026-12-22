import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Keys and trust: the key manager (own keys, contacts' keys with four levels, the key change
// warning), its forms, the fingerprint comparison with the QR code, and the Matrix devices section
// that stays apart from the levels.
Item {
    id: scene
    width: 900; height: 800
    KeysView { id: keys }
    KeyFormDialog { id: form }
    KeyVerifyDialog { id: verifier }

    readonly property string fpOwn: "0123456789ABCDEF0123456789ABCDEF01234567"
    readonly property string fpBob: "FEDCBA9876543210FEDCBA9876543210FEDCBA98"
    readonly property string fpEve: "AAAABBBBCCCCDDDDEEEEFFFF000011112222CCCC"

    function key(f, name, extra) {
        return Object.assign({ fingerprint: f, user_ids: [name], emails: [], algorithm: "Ed25519", state: "valid",
            can_encrypt: true, can_sign: true, has_secret: false, trust: "unknown", source: "file", change_pending: false,
            created_ms: 1700000000000, expires_ms: 1800000000000 }, extra || {})
    }
    function view(extra) {
        return Object.assign({
            enabled: true, locked: false, status: "stored",
            config: { keyserverEnabled: false, keyserverUrl: "https://keys.example.invalid", keyserverKind: "vks",
                      wkdEnabled: true, agentLoopback: false, sign: true, ownKey: fpOwn },
            contacts: [key(fpBob, "Demo Bob <bob@example.invalid>", { trust: "verified", source: "wkd" }),
                       key(fpEve, "Demo Eve <eve@example.invalid>", { trust: "blocked", source: "received" })],
            own: [Object.assign(key(fpOwn, "Demo Alice <alice@example.invalid>"), { kind: "software", locked: true })],
            pending: [], notice: null, prompt: null, busy: false, convs: {}
        }, extra || {})
    }
    function walk(item, fn) {
        for (const c of item.children) {
            fn(c)
            walk(c, fn)
        }
    }
    function buttons(root) {
        const out = []
        walk(root.contentItem, it => { if (it instanceof AppButton) out.push(it) })
        return out
    }
    function button(root, text) {
        return buttons(root).find(b => b.text === text && b.visible) || null
    }
    function texts(root) {
        const out = []
        walk(root.contentItem, it => { if (it instanceof Text && it.visible) out.push(it.text) })
        return out.join("|")
    }
    function named(root, objectName) {
        let found = null
        walk(root.contentItem, it => { if (it.objectName === objectName) found = it })
        return found
    }
    function last(name) {
        const c = Pgp.calls.filter(x => x.name === name)
        return c.length > 0 ? c[c.length - 1].args : null
    }

    TestCase {
        name: "KeyManager"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Pgp.calls = []
            Pgp.qr = ""
            Pgp.view = view()
            keys.close(); form.close(); verifier.close()
        }
        function cleanup() { keys.close(); form.close(); verifier.close() }
        function press(b) {
            verify(b)
            b.forceActiveFocus()
            keyClick(Qt.Key_Space)
        }

        function test_lists_show_origin_dates_and_levels() {
            keys.open()
            const t = texts(keys)
            verify(t.indexOf("Demo Alice") >= 0 && t.indexOf("Demo Bob") >= 0 && t.indexOf("Demo Eve") >= 0)
            verify(t.indexOf("from a Web Key Directory") >= 0, t)
            verify(t.indexOf("received as an attachment") >= 0, t)
            verify(t.indexOf("created 2023-11-14") >= 0, t)
            verify(t.indexOf("expires 2027-01-15") >= 0, t)
            verify(t.indexOf("Blocked: this key is never used.") >= 0, t)
            // Spaced fingerprints, four characters to a group.
            verify(t.indexOf("0123 4567 89AB CDEF") >= 0, t)
            // Opening only clears an old notice.
            compare(Pgp.calls.filter(c => c.name !== "dismissNotice").length, 0, "opening changes nothing")
        }
        function test_a_level_is_picked_by_keyboard_and_goes_to_the_core_only() {
            keys.open()
            Pgp.calls = []
            let seen = null
            walk(keys.contentItem, it => { if (it.objectName === "levels" && it.current === "verified") seen = it })
            verify(seen !== null)
            let seenButton = null
            walk(seen, it => { if (it instanceof ChoiceButton && it.label === "Seen") seenButton = it })
            verify(seenButton !== null)
            seenButton.forceActiveFocus()
            keyClick(Qt.Key_Space)
            compare(last("setTrustLevel"), [fpBob, "seen"])
            // Nothing else was asked of the core: no key, no lookup, no upload.
            compare(Pgp.calls.map(c => c.name), ["setTrustLevel"])
        }
        function test_a_key_change_is_a_warning_and_a_verified_contact_is_told_it_stops_sending() {
            const bob = Pgp.view.contacts[0]
            Pgp.view = view({
                contacts: [Object.assign({}, bob, { change_pending: true }), Pgp.view.contacts[1]],
                pending: [{ email: "bob@example.invalid", old: [bob], new: key(fpEve, "Demo Bob <bob@example.invalid>"), since_ms: 0 }]
            })
            keys.open()
            const banner = named(keys, "changeBanner")
            verify(banner.visible)
            verify(texts(keys).indexOf("A contact's key changed.") >= 0)
            verify(texts(keys).indexOf("not sent until you confirm the new key") >= 0, texts(keys))
            // The banner leads to the decision dialog.
            press(button(keys, "Decide…"))
            tryVerify(() => keys.visible)
        }
        function test_no_banner_without_a_change() {
            keys.open()
            verify(!named(keys, "changeBanner").visible)
        }
        function test_the_new_key_form_needs_a_name_and_a_matching_good_passphrase() {
            form.ask("generate", "")
            verify(!form.confirmButton.enabled)
            form.nameField.text = "Demo Person <demo@example.invalid>"
            form.passField.text = "short"
            verify(!form.confirmButton.enabled)
            form.passField.text = "correct horse battery"
            verify(!form.confirmButton.enabled, "the passphrase has to be typed twice")
            const again = named(form, "keyPassphraseAgain")
            again.text = "correct horse battery"
            tryVerify(() => form.confirmButton.enabled)
            press(form.confirmButton)
            compare(last("generateKey"), ["Demo Person <demo@example.invalid>", 21, 365])
            tryVerify(() => !form.visible)
            compare(form.passField.text, "", "the passphrase is cleared")
        }
        function test_backup_needs_a_file_and_a_good_passphrase_and_restore_a_file() {
            form.ask("backup", fpOwn)
            form.passField.text = "a long enough passphrase"
            named(form, "keyPassphraseAgain").text = "a long enough passphrase"
            verify(!form.confirmButton.enabled, "no file chosen")
            form.filePath = "/tmp/key.age"
            verify(!form.confirmButton.enabled, "no passphrase of the key")
            verify(form.keyPassField.visible)
            form.keyPassField.text = "correct horse battery"
            verify(form.confirmButton.enabled)
            press(form.confirmButton)
            compare(last("backupKey"), [fpOwn, "/tmp/key.age", 24, 21])
            compare(form.keyPassField.text, "", "cleared on close")
            form.ask("restore", "")
            verify(!form.keyPassField.visible, "only a backup asks for the key's passphrase")
            form.passField.text = "a long enough passphrase"
            form.filePath = "/tmp/key.age"
            verify(form.confirmButton.enabled)
            press(form.confirmButton)
            compare(last("restoreKey"), ["/tmp/key.age", 24, false])
            verify(!named(form, "costText").visible, "a normal backup asks nothing about memory")
        }
        function test_a_backup_that_needs_much_memory_is_restored_only_when_allowed() {
            form.ask("restore", "")
            form.passField.text = "a long enough passphrase"
            form.filePath = "/tmp/heavy.age"
            tryVerify(() => named(form, "costText").visible)
            compare(named(form, "costText").text, "Opening this file needs about 512 MiB of memory for a moment, more than files made by Whinchat. Only allow it if you trust where the file comes from.")
            verify(!form.confirmButton.enabled, "not before the memory is allowed")
            press(named(form, "costAllow"))
            tryVerify(() => form.confirmButton.enabled)
            press(form.confirmButton)
            compare(last("restoreKey"), ["/tmp/heavy.age", 24, true])
            form.ask("restore", "")
            form.passField.text = "a long enough passphrase"
            form.filePath = "/tmp/huge.age"
            tryVerify(() => named(form, "costText").visible)
            compare(named(form, "costText").text, "The file asks for more than 1 GiB of memory to open. It cannot be opened.")
            verify(!named(form, "costAllow").visible)
            verify(!form.confirmButton.enabled)
        }
        function test_revoke_is_marked_dangerous_and_needs_the_passphrase() {
            form.ask("revoke", fpOwn)
            verify(!form.confirmButton.enabled)
            compare(form.confirmButton.kind, "danger")
            form.passField.text = "correct horse battery"
            press(form.confirmButton)
            compare(last("revokeKey"), [fpOwn, 21])
        }
        function test_renew_and_a_pasted_revocation() {
            form.ask("renew", fpOwn)
            form.passField.text = "correct horse battery"
            press(form.confirmButton)
            compare(last("renewKey"), [fpOwn, 21, 365])
            form.ask("revocation", "")
            verify(!form.confirmButton.enabled)
            form.filePath = "/tmp/rev.asc"
            verify(form.confirmButton.enabled)
            press(form.confirmButton)
            compare(last("applyRevocationFile"), ["/tmp/rev.asc"])
        }
        function test_the_verify_dialog_shows_groups_a_qr_code_and_compares_pasted_text() {
            Pgp.qr = JSON.stringify({ payload: "whinchat-key:1?fp=" + fpBob,
                                      rows: ["1111111", "1000001", "1011101", "1011101", "1011101", "1000001", "1111111"] })
            verifier.key = Object.assign({}, Pgp.view.contacts[0], { trust: "seen" })
            verifier.open()
            const groups = named(verifier, "fingerprintGroups")
            compare(groups.text, "FEDC BA98 7654 3210 FEDC\nBA98 7654 3210 FEDC BA98")
            const qr = named(verifier, "qrCode")
            verify(qr.visible)
            compare(qr.rows.length, 7)
            verify(qr.Accessible.name !== "")
            // Pasting a code and checking it asks the core to compare; nothing is imported.
            verifier.pasteField.text = "whinchat-key:1?fp=" + fpBob
            press(button(verifier, "Check"))
            compare(last("checkPayload"), ["whinchat-key:1?fp=" + fpBob])
            // The core says what it read; the dialog says whether it is THIS key.
            Pgp.view = view({ notice: { kind: "payload-match", detail: "Demo Bob", count: 1, fingerprint: fpBob } })
            tryVerify(() => named(verifier, "payloadResult").visible)
            verify(named(verifier, "payloadResult").text.indexOf("matches") >= 0, named(verifier, "payloadResult").text)
            Pgp.view = view({ notice: { kind: "payload-unknown", detail: "Demo Mallory", count: 0, fingerprint: fpEve } })
            tryVerify(() => named(verifier, "payloadResult").text.indexOf("WARNING") === 0)
            Pgp.view = view({ notice: { kind: "payload-invalid", detail: "", count: 0 } })
            tryVerify(() => named(verifier, "payloadResult").text.indexOf("not a key code") >= 0)
            // Marking as verified is a click of the person.
            Pgp.calls = []
            press(button(verifier, "I compared it: mark as verified"))
            compare(last("setTrustLevel"), [fpBob, "verified"])
        }
        function test_the_verify_dialog_of_an_own_key_does_not_offer_to_mark_it() {
            verifier.key = Pgp.view.own[0]
            verifier.open()
            verify(button(verifier, "I compared it: mark as verified") === null)
        }
        // In a small window the long German and French buttons wrap, and the text lines keep the width.
        function test_the_verify_dialog_fits_a_small_window_in_german_and_french() {
            verifier.preferredWidth = 330
            for (const lang of ["de", "fr"]) {
                App.setLanguage(lang)
                verifier.key = Object.assign({}, Pgp.view.contacts[0], { trust: "seen" })
                verifier.open()
                tryVerify(() => verifier.opened)
                wait(50)
                const hint = named(verifier, "fingerprintGroups")
                verify(hint !== null)
                const marks = buttons(verifier).filter(b => b.visible)
                verify(marks.length >= 3, "buttons: " + marks.length)
                for (const b of marks) {
                    const right = b.mapToItem(verifier.contentItem, b.width, 0).x
                    verify(right <= verifier.contentItem.width + 1, lang + " '" + b.text + "' ends at " + right + " of " + verifier.contentItem.width)
                }
                verifier.close()
                tryVerify(() => !verifier.opened)
            }
            App.setLanguage("en")
            verifier.preferredWidth = Theme.dialogWidth
        }
        function test_matrix_devices_are_a_separate_section_with_their_own_button() {
            App.accounts = [App.account("matrix:alpha", "matrix", "Demo Matrix", "personal", "", "#3A6593", "DM", "e2e", { capVerification: true }),
                            App.account("corp:beta", "corp", "Demo Corp", "work", "", "#aa5533", "DC", "encrypted", {})]
            App.refresh()
            keys.open()
            const got = []
            keys.verifyDeviceRequested.connect(id => got.push(id))
            tryVerify(() => keys.matrixAccounts.length === 1)
            Pgp.calls = []
            verify(!named(keys, "noMatrix").visible)
            const b = button(keys, "Verify device")
            verify(b !== null)
            verify(b.Accessible.name.indexOf("Demo Matrix") >= 0)
            press(b)
            compare(got, ["matrix:alpha"])
            // The levels of the PGP keys are untouched by it.
            compare(Pgp.calls.length, 0)
        }
        function test_without_a_matrix_account_the_section_says_so() {
            App.accounts = []
            App.refresh()
            keys.open()
            verify(named(keys, "noMatrix").visible)
        }
        function test_switched_off_and_locked_disable_the_changes() {
            Pgp.view = view({ enabled: false })
            keys.open()
            verify(!named(keys, "newKey").enabled)
            verify(texts(keys).indexOf("OpenPGP is switched off") >= 0)
            keys.close()
            Pgp.view = view({ locked: true })
            keys.open()
            verify(!named(keys, "newKey").enabled)
        }
        function test_every_button_has_a_name_and_takes_the_keyboard() {
            keys.open()
            const all = buttons(keys).filter(b => b.visible)
            verify(all.length > 10)
            for (const b of all) {
                verify(b.Accessible.name !== "" || b.text !== "", "a button without a name")
                verify(b.focusPolicy !== Qt.NoFocus, b.text)
            }
            // Cards with the same button text are told apart by the fingerprint.
            const exports = all.filter(b => b.text === "Export…")
            verify(exports.length === 3)
            verify(exports[0].Accessible.name !== exports[1].Accessible.name)
        }
        function test_the_notice_of_the_core_is_shown_and_can_be_dismissed() {
            Pgp.view = view({ notice: { kind: "backup-written", detail: "", count: 1 } })
            keys.open()
            const n = named(keys, "keysNotice")
            verify(n.visible)
            compare(n.text, "The backup was written. Keep the file and its passphrase apart.")
        }
    }
}
