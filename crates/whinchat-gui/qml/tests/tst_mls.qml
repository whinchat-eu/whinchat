import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 700; height: 900
    MlsBar { id: bar; accountId: "talk:a1"; convId: "c1"; width: 660 }
    PgpBadge { id: badge; width: 300; y: 400 }
    MlsSettings { id: settings; width: 660; y: 500 }
    MlsIdentities { id: idents; width: 660; y: 700 }

    function conv(phase, extra) {
        const c = Object.assign({ key: "talk:a1|c1", eligible: true, on: true, phase: phase, verified: false,
            keyChanged: false, hasOffer: false, required: false }, extra || {})
        Mls.view = { enabled: true, rule: "free", status: "stored", convs: { "talk:a1|c1": c } }
    }
    function find(name) {
        return tc.findChild(bar, name)
    }

    TestCase {
        id: tc
        name: "Mls"; when: windowShown
        function init() {
            App.language = "en"
            App.init()
            Mls.calls = []
            Mls.view = { enabled: false, rule: "free", status: "stored", convs: {} }
        }

        function test_hidden_when_off_or_not_eligible() {
            compare(bar.visible, false)
            conv("idle", { eligible: false })
            compare(bar.visible, false)
            conv("idle")
            compare(bar.visible, true)
            Mls.view = Object.assign({}, Mls.view, { enabled: false })
            compare(bar.visible, false)
        }

        function test_a_session_while_switched_off_offers_only_the_end() {
            // Off (by the person or the policy) with a session: nothing is sent in the chat, and
            // ending the session is the way out.
            for (const rule of ["free", "forbidden"]) {
                conv("active")
                Mls.view = Object.assign({}, Mls.view, { enabled: false, rule: rule })
                Mls.view.convs["talk:a1|c1"].on = false
                Mls.view = Object.assign({}, Mls.view)
                compare(bar.visible, true, rule)
                compare(find("mlsLine").text, App.tr("mls-bar-off", 0))
                verify(App.tr("mls-bar-off", 0) !== "mls-bar-off")
                verify(find("mlsEnd").visible, rule)
                verify(!find("mlsVerify").visible && !find("mlsRebuild").visible && !find("mlsStart").visible)
            }
            // Nothing to end: hidden as before.
            conv("idle")
            Mls.view = Object.assign({}, Mls.view, { enabled: false })
            compare(bar.visible, false)
        }

        function test_start_needs_the_confirmation() {
            conv("idle")
            verify(find("mlsStart").visible)
            find("mlsStart").clicked()
            // Nothing is sent before the dialog is confirmed.
            compare(Mls.calls.length, 0)
            const dlg = find("mlsStartDialog")
            tryVerify(() => dlg.visible)
            findChild(dlg, "mlsStartConfirm").clicked()
            compare(Mls.calls[0].name, "act")
            compare(Mls.calls[0].args, ["talk:a1", "c1", "start"])
        }

        function test_invitation_offers_accept_and_decline() {
            conv("invited")
            verify(find("mlsAccept").visible && find("mlsDecline").visible)
            verify(!find("mlsStart").visible && !find("mlsEnd").visible)
            compare(find("mlsLine").text, App.tr("mls-bar-invited", 0))
            find("mlsAccept").clicked()
            compare(Mls.calls[0].args[2], "accept")
            find("mlsDecline").clicked()
            compare(Mls.calls[1].args[2], "decline")
        }

        function test_active_and_verification() {
            conv("active", { safetyNumber: "12345 67890 12345 67890 12345 67890 12345 67890 12345 67890 12345 67890",
                             codeText: "whinchat-mls:1?sn=" + "1234567890".repeat(6) })
            compare(find("mlsLine").text, App.tr("mls-bar-active-unverified", 0))
            verify(find("mlsVerify").visible && find("mlsEnd").visible)
            find("mlsVerify").clicked()
            const dlg = find("mlsVerifyDialog")
            tryVerify(() => dlg.visible)
            verify(findChild(dlg, "mlsSafetyNumber").text.indexOf("12345 67890") === 0)
            findChild(dlg, "mlsMarkVerified").clicked()
            compare(Mls.calls[Mls.calls.length - 1].name, "setLevel")
            compare(Mls.calls[Mls.calls.length - 1].args, ["talk:a1|c1", "verified"])
            dlg.close()
            conv("active", { verified: true })
            compare(find("mlsLine").text, App.tr("mls-bar-active-verified", 0))
        }

        function test_broken_offers_rebuild_and_required_hides_end() {
            conv("out-of-step")
            verify(bar.warn)
            verify(find("mlsRebuild").visible)
            find("mlsRebuild").clicked()
            compare(Mls.calls[0].args[2], "rebuild")
            conv("peer-restarted", { hasOffer: true })
            verify(find("mlsAccept").visible && !find("mlsRebuild").visible)
            conv("active", { required: true })
            verify(!find("mlsEnd").visible)
            // An end from the other side leaves the decision here: rebuild or end too.
            conv("ended-by-peer")
            compare(find("mlsLine").text, App.tr("mls-bar-ended-by-peer", 0))
            verify(find("mlsRebuild").visible && find("mlsEnd").visible)
            conv("ended-by-peer", { required: true })
            compare(find("mlsLine").text, App.tr("mls-bar-ended-by-peer-required", 0))
            verify(!find("mlsEnd").visible)
        }

        function test_a_blocked_key_offers_no_start() {
            conv("idle", { level: "blocked" })
            verify(bar.warn)
            compare(find("mlsLine").text, App.tr("mls-bar-blocked", 0))
            verify(!find("mlsStart").visible)
            conv("idle", { level: "seen" })
            verify(find("mlsStart").visible)
        }

        function test_identities_in_the_key_manager() {
            verify(tc.findChild(idents, "mlsNoIdentities").visible)
            const id = { key: "talk:a1|c1", title: "Demo Bravo", fingerprint: "AAAA BBBB", level: "unknown",
                         keyChanged: true, phase: "idle",
                         history: [{ fingerprint: "CCCC DDDD", atMs: 0, level: "verified" }] }
            Mls.view = { enabled: true, rule: "free", status: "stored", convs: {}, own: "EEEE FFFF", identities: [id] }
            verify(!tc.findChild(idents, "mlsNoIdentities").visible)
            verify(tc.findChild(idents, "mlsOwnKey").text.indexOf("EEEE FFFF") > 0)
            const card = tc.findChild(idents, "mlsIdentity")
            compare(tc.findChild(card, "mlsFingerprint").text, "AAAA BBBB")
            verify(tc.findChild(card, "mlsKeyChanged").visible)
            verify(tc.findChild(card, "mlsHistoryEntry").text.indexOf("CCCC DDDD") > 0)
            // "Verified" only while a session runs.
            const levels = tc.findChild(card, "mlsLevels")
            compare(levels.choices.map(c => c.value), ["unknown", "seen", "blocked"])
            levels.picked("blocked")
            compare(Mls.calls[Mls.calls.length - 1].name, "setLevel")
            compare(Mls.calls[Mls.calls.length - 1].args, ["talk:a1|c1", "blocked"])
            Mls.view = Object.assign({}, Mls.view, { identities: [Object.assign({}, id, { phase: "active" })] })
            const levels2 = tc.findChild(tc.findChild(idents, "mlsIdentity"), "mlsLevels")
            compare(levels2.choices.map(c => c.value), ["unknown", "seen", "verified", "blocked"])
        }

        function test_badge_labels() {
            badge.pgp = { mls: "text" }
            compare(badge.label, App.tr("mls-badge-text", 0))
            verify(!badge.warn)
            badge.pgp = { mls: "warn" }
            verify(badge.warn)
            badge.pgp = null
        }

        function test_plain_text_in_a_session_is_marked() {
            badge.pgp = { mls: "plain" }
            verify(badge.visible)
            verify(badge.warn)
            compare(badge.label, App.tr("mls-badge-plain", 0))
            compare(badge.icon, "warning-circle")
            const line = findChild(badge, "pgpBadgeLine")
            compare(line.text, App.tr("mls-badge-plain", 0))
            compare(line.Accessible.name, App.tr("mls-badge-plain", 0))
            badge.pgp = null
        }

        function test_settings_offer_start_again_for_a_lost_state() {
            // The bar shows only in a one-to-one chat with the feature on: the settings page is
            // the way back for a person without such a chat, or after switching off.
            const again = findChild(settings, "mlsForgetUnreadable")
            verify(again && !again.visible)
            Mls.view = { enabled: false, rule: "free", status: "unreadable", convs: {} }
            verify(again.visible)
            // Only after a confirmation that names what is lost (EN-18).
            again.clicked()
            compare(Mls.calls.length, 0)
            const dlg = findChild(settings, "mlsForgetDialog")
            tryVerify(() => dlg.visible)
            compare(dlg.message, App.tr("mls-forget-body", 0))
            verify(App.tr("mls-forget-body", 0) !== "mls-forget-body")
            dlg.confirmed()
            dlg.close()
            compare(Mls.calls[Mls.calls.length - 1].name, "forgetUnreadable")
        }
        function test_the_bar_starts_again_only_after_the_confirmation() {
            conv("idle")
            Mls.view = Object.assign({}, Mls.view, { status: "unreadable" })
            compare(find("mlsLine").text, App.tr("mls-bar-unreadable", 0))
            verify(find("mlsLine").text.indexOf("mls-state.bin") >= 0)
            find("mlsForgetUnreadable").clicked()
            compare(Mls.calls.length, 0)
            const dlg = find("mlsForgetDialog")
            tryVerify(() => dlg.visible)
            dlg.confirmed()
            dlg.close()
            compare(Mls.calls[0].name, "forgetUnreadable")
        }
        function test_a_crossed_invitation_while_switched_off_offers_the_end() {
            // Both sides invited at once and this side answers the other's invitation (V2): it
            // sends nothing, so with the feature off the bar stays with the end as the way out.
            conv("invited", { crossed: true, hasOffer: true })
            Mls.view = Object.assign({}, Mls.view, { enabled: false })
            compare(bar.visible, true)
            compare(find("mlsLine").text, App.tr("mls-bar-off", 0))
            verify(find("mlsEnd").visible)
            verify(!find("mlsAccept").visible && !find("mlsDecline").visible)
            // A plain invitation while off is not held up: no bar.
            conv("invited", { hasOffer: true })
            Mls.view = Object.assign({}, Mls.view, { enabled: false })
            compare(bar.visible, false)
        }
        function test_settings_switch_and_policy() {
            const sw = findChild(settings, "mlsSwitch")
            verify(sw.enabled)
            Mls.view = { enabled: false, rule: "forbidden", status: "stored", convs: {} }
            verify(!sw.enabled)
        }
    }
}
