import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    id: scene
    width: 800; height: 700
    VerifyDialog { id: dlg }
    Component {
        id: detailComponent
        AccountDetail {
            width: 560
            model: ({ accountId: "matrix:alpha", label: "Demo Matrix", name: "Demo Matrix", abbr: "DM", color: "#3A6593", areaId: "",
                      level: "e2e", state: "connected", errorText: "", allowUnprotected: false, capPresence: false, capVerification: true,
                      syncOut: false, syncIn: false, processState: "", processText: "", processTip: "", processRestarts: 0, sandboxSummary: "" })
        }
    }

    TestCase {
        name: "VerifyDialog"; when: windowShown
        function init() { App.language = "en"; App.init(); App.verifyCalls = []; App.verifyEmit("idle"); dlg.close() }
        function cleanup() { dlg.close() }
        function findButton(text, item) {
            for (const c of (item || dlg.contentItem).children) {
                if (c instanceof AppButton && c.text === text && c.visible) return c
                const r = findButton(text, c)
                if (r) return r
            }
            return null
        }
        function texts() {
            const out = []
            const walk = it => { for (const c of it.children) { if (c instanceof Text && c.visible) out.push(c.text); walk(c) } }
            walk(dlg.contentItem)
            return out.join("|")
        }
        // Operates a button the way a keyboard user does.
        function press(button) {
            verify(button)
            button.forceActiveFocus()
            keyClick(Qt.Key_Space)
        }
        function open() { dlg.show("matrix:alpha"); tryCompare(dlg, "opened", true) }

        function test_idle_explains_and_starts() {
            open()
            verify(texts().indexOf("Open this account on your other device") >= 0)
            verify(texts().indexOf("Other people are verified from the people list") >= 0, "the limit is said")
            press(findButton("Start verification"))
            compare(App.verifyCalls.join(), "start matrix:alpha")
            tryCompare(dlg, "phase", "waiting")
            verify(texts().indexOf("Waiting for the other device") >= 0)
            verify(findButton("Cancel verification"))
        }
        function test_an_incoming_request_is_accepted() {
            App.verifyEmit("requested", { account: "matrix:alpha" })
            open()
            verify(texts().indexOf("Another device asked to verify") >= 0)
            press(findButton("Accept request"))
            compare(App.verifyCalls.join(), "accept matrix:alpha")
        }
        function test_the_emoji_are_compared_and_confirmed() {
            open()
            const seven = [["🐶", "Dog"], ["🐱", "Cat"], ["🦁", "Lion"], ["🐎", "Horse"], ["🦄", "Unicorn"], ["🐷", "Pig"], ["🐘", "Elephant"]]
            App.verifyEmit("emojis", { account: "matrix:alpha", emojis: seven.map(e => ({ symbol: e[0], description: e[1] })) })
            tryCompare(dlg, "phase", "emojis")
            const t = texts()
            for (const e of seven)
                verify(t.indexOf(e[0]) >= 0 && t.indexOf(e[1]) >= 0, e[1])
            verify(t.indexOf("Compare these emoji") >= 0)
            verify(!findButton("Cancel verification"), "match or no match, not a third way")
            press(findButton("They match"))
            compare(App.verifyCalls.join(), "confirm matrix:alpha true")
            tryCompare(dlg, "phase", "confirmed")
            verify(texts().indexOf("Waiting for the other device to confirm") >= 0)
        }
        function test_no_match_ends_it_and_offers_another_try() {
            open()
            App.verifyEmit("emojis", { account: "matrix:alpha", emojis: [{ symbol: "🐶", description: "Dog" }] })
            tryCompare(dlg, "phase", "emojis")
            press(findButton("They do not match"))
            compare(App.verifyCalls.join(), "confirm matrix:alpha false")
            tryCompare(dlg, "phase", "cancelled")
            verify(texts().indexOf("Reason given: ") >= 0 && texts().indexOf("Mismatch") >= 0)
            verify(findButton("Try again"))
            verify(findButton("Close"))
        }
        function test_done_only_closes() {
            open()
            App.verifyEmit("done", { account: "matrix:alpha" })
            tryCompare(dlg, "phase", "done")
            verify(texts().indexOf("Verified.") >= 0)
            verify(!findButton("Try again") && !findButton("Start verification"))
            press(findButton("Close"))
            tryCompare(dlg, "opened", false)
        }
        function test_an_error_of_the_service_is_shown() {
            open()
            App.verifyEmit("failed", { account: "matrix:alpha", error: "This is not supported." })
            tryCompare(dlg, "phase", "failed")
            verify(texts().indexOf("The verification could not be started") >= 0)
            verify(texts().indexOf("This is not supported.") >= 0)
            verify(findButton("Try again"))
        }
        function test_the_verification_of_another_account_is_not_shown() {
            App.verifyEmit("emojis", { account: "matrix:beta", emojis: [{ symbol: "🐶", description: "Dog" }] })
            open()
            compare(dlg.phase, "idle")
            verify(!findButton("They match"))
        }
        function test_closing_ends_a_running_verification() {
            open()
            App.verifyEmit("waiting", { account: "matrix:alpha" })
            dlg.close()
            tryCompare(dlg, "opened", false)
            verify(App.verifyCalls.indexOf("close") >= 0, "the core is told, it ends the flow")
        }
        function test_the_account_settings_offer_the_dialog_and_hint_at_a_waiting_request() {
            const d = createTemporaryObject(detailComponent, scene)
            verify(d)
            const find = (pred, item) => { const kids = Array.from(item.data || item.children || []).concat(item.contentItem ? [item.contentItem] : []); for (const c of kids) { if (pred(c)) return c; const r = find(pred, c); if (r) return r } return null }
            const button = find(c => c instanceof AppButton && c.text === "Verify device" && c.visible, d)
            verify(button, "a backend with device verification offers it")
            verify(!find(c => c instanceof Text && c.visible && c.text.indexOf("Another device asked") === 0, d))
            App.verifyEmit("requested", { account: "matrix:alpha" })
            verify(find(c => c instanceof Text && c.visible && c.text.indexOf("Another device asked") === 0, d), "a waiting request is pointed out")
            press(button)
            const inner = find(c => c instanceof VerifyDialog, d)
            tryCompare(inner, "opened", true)
            compare(inner.accountId, "matrix:alpha")
            inner.close()
        }
        function test_a_backend_without_device_verification_has_no_button() {
            const d = createTemporaryObject(detailComponent, scene, { model: ({ accountId: "talk:gamma", label: "Demo Gamma", name: "Demo Gamma", abbr: "DG", color: "#1E7D4F", areaId: "",
                      level: "unprotected", state: "connected", errorText: "", allowUnprotected: false, capPresence: false, capVerification: false,
                      syncOut: false, syncIn: false, processState: "", processText: "", processTip: "", processRestarts: 0, sandboxSummary: "" }) })
            const find = (pred, item) => { const kids = Array.from(item.data || item.children || []).concat(item.contentItem ? [item.contentItem] : []); for (const c of kids) { if (pred(c)) return c; const r = find(pred, c); if (r) return r } return null }
            verify(!find(c => c instanceof AppButton && c.text === "Verify device" && c.visible, d))
        }
    }
}
