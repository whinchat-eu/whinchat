import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 700; height: 900
    PgpBadge { id: badge; width: 300 }
    SettingsPgp { id: page; width: 660; height: 880 }
    PgpComposerButton { id: composerButton; conversation: "acct|c1"; x: 0; y: 600; width: 160; height: 40 }

    readonly property string fp: "0123456789ABCDEF0123456789ABCDEF01234567"
    readonly property string fp2: "FEDCBA9876543210FEDCBA9876543210FEDCBA98"

    function contact(f, name, extra) {
        return Object.assign({ fingerprint: f, user_ids: [name], emails: [], algorithm: "Ed25519", state: "valid",
            can_encrypt: true, can_sign: true, has_secret: false, trust: "unverified", source: "file", change_pending: false }, extra || {})
    }

    TestCase {
        name: "Pgp"; when: windowShown
        function init() {
            App.language = "en"
            App.init()
            Pgp.calls = []
            Pgp.view = {
                enabled: true, locked: false, status: "stored",
                config: { keyserverEnabled: false, keyserverUrl: "https://keys.example.invalid", keyserverKind: "vks",
                          wkdEnabled: true, agentLoopback: false, sign: true, ownKey: fp },
                contacts: [contact(fp2, "Bob <bob@example.invalid>")],
                own: [Object.assign(contact(fp, "Alice <alice@example.invalid>"), { kind: "software", locked: false })],
                pending: [], notice: null, prompt: null, busy: false, convs: {}
            }
        }
        function labelOf(state, extra) {
            badge.pgp = Object.assign({ state: state, hash: "h", outside: false }, extra || {})
            return badge.label
        }

        function test_badge_says_what_is_known() {
            compare(labelOf("done", { signature: { state: "good", verified: true } }), App.tr("pgp-badge-signed-verified"))
            compare(badge.verified, true)
            compare(badge.icon, "shield-check")
            compare(labelOf("done", { signature: { state: "good", verified: false } }), App.tr("pgp-badge-signed"))
            // The reserved shield is for verified keys only.
            compare(badge.verified, false)
            compare(badge.icon, "shield")
            compare(labelOf("done", { signature: { state: "none" } }), App.tr("pgp-badge-sig-none"))
            compare(labelOf("done", { signature: { state: "bad" } }), App.tr("pgp-badge-sig-bad"))
            compare(badge.warn, true)
            compare(badge.icon, "warning-circle")
            compare(labelOf("done", { signature: { state: "revoked", fingerprint: fp } }), App.tr("pgp-badge-sig-revoked"))
            compare(labelOf("locked", { fingerprint: fp, kind: "passphrase" }), App.tr("pgp-badge-locked"))
            compare(labelOf("no-key"), App.tr("pgp-badge-no-key"))
            compare(labelOf("invalid"), App.tr("pgp-badge-invalid"))
            compare(labelOf("pending"), App.tr("pgp-badge-pending"))
        }
        function test_badge_hidden_without_a_block() {
            badge.pgp = null
            compare(badge.visible, false)
        }
        function test_every_state_has_a_text() {
            for (const s of ["pending", "locked", "token", "no-key", "invalid", "too-large", "not-text", "multiple"])
                verify(App.tr("pgp-badge-" + s) !== "pgp-badge-" + s, s)
            for (const s of ["none", "bad", "unknown-key", "expired", "revoked", "weak"])
                verify(App.tr("pgp-badge-sig-" + s) !== "pgp-badge-sig-" + s, s)
        }

        function test_composer_button_is_off_until_switched_on() {
            compare(composerButton.active, false)
            compare(composerButton.visible, true)
            Pgp.view = Object.assign({}, Pgp.view, { convs: { "acct|c1": { enabled: true, sign: true, hint: false,
                recipients: [{ fingerprint: fp2, known: true, state: "valid", verified: false, changePending: false, userId: "Bob" }] } } })
            compare(composerButton.active, true)
            compare(composerButton.ready, true)
        }
        function test_composer_button_hidden_when_the_feature_is_off() {
            Pgp.view = Object.assign({}, Pgp.view, { enabled: false })
            compare(composerButton.visible, false)
        }
        function test_composer_not_ready_without_recipient_or_own_key() {
            Pgp.view = Object.assign({}, Pgp.view, { convs: { "acct|c1": { enabled: true, sign: true, hint: false, recipients: [] } } })
            compare(composerButton.ready, false)
        }

        function test_settings_page_switch_and_keys_listed() {
            compare(page.on, true)
            compare(page.view.contacts.length, 1)
            compare(page.view.own.length, 1)
        }
        function test_settings_page_hides_keys_while_the_feature_is_off_or_locked() {
            Pgp.view = Object.assign({}, Pgp.view, { enabled: false })
            compare(page.on, false)
            Pgp.view = Object.assign({}, Pgp.view, { enabled: true, locked: true })
            compare(page.locked, true)
        }
        function test_a_lost_key_list_warns_and_offers_an_empty_start() {
            Pgp.view = Object.assign({}, Pgp.view, { status: "missing" })
            const button = findChild(page, "startEmptyButton")
            verify(App.tr("pgp-status-missing") !== "pgp-status-missing")
            compare(button.visible, true)
            // Nothing happens before the person confirmed a dialog that names what is lost and
            // the way back through a copy first (EN-18).
            const calls = Pgp.calls.length
            button.clicked()
            compare(Pgp.calls.length, calls)
            const dlg = findChild(page, "startEmptyDialog")
            tryVerify(() => dlg.visible)
            compare(dlg.message, App.tr("pgp-start-empty-text", 0))
            verify(dlg.message.indexOf("pgp-keys.bin") >= 0)
            verify(dlg.message.indexOf("pgp-keys.bin") < dlg.message.indexOf("Restore a backup"))
            dlg.close()
            tryVerify(() => !dlg.visible)
            compare(Pgp.calls.length, calls)
            button.clicked()
            tryVerify(() => dlg.visible)
            dlg.confirmed()
            dlg.close()
            compare(Pgp.calls[Pgp.calls.length - 1].name, "startEmptyList")
            compare(button.visible, false)
            // A list that did not open blocks sending the same way, and is ended the same way.
            for (const how of ["unreadable", "rolled-back"]) {
                Pgp.view = Object.assign({}, Pgp.view, { status: how })
                compare(button.visible, true, how)
            }
            Pgp.view = Object.assign({}, Pgp.view, { status: "stored" })
            compare(button.visible, false)
        }
        function test_keyring_that_does_not_answer_says_so_and_offers_an_empty_start() {
            // The stored list cannot be opened: nothing is sent, and the person has a way out.
            Pgp.view = Object.assign({}, Pgp.view, { status: "blocked" })
            verify(App.tr("pgp-status-blocked") !== "pgp-status-blocked")
            const line = findChild(page, "pgpStatusLost")
            compare(line.visible, true)
            compare(line.text, App.tr("pgp-status-blocked", 0))
            compare(findChild(page, "startEmptyButton").visible, true)
            // Its dialog says the stored list stays and what is missing for this run.
            compare(findChild(page, "startEmptyDialog").message, App.tr("pgp-start-empty-text-blocked", 0))
        }
        function test_notice_text_uses_the_translation() {
            compare(page.noticeText({ kind: "imported", count: 2, detail: "" }), App.trArgs("pgp-notice-imported", JSON.stringify({ count: 2, email: "" })))
            verify(page.noticeText({ kind: "key-change", count: 1, detail: "bob@example.invalid" }).indexOf("bob@example.invalid") >= 0)
        }
    }
}
