import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 600; height: 800
    SignInView { id: view; width: 600; height: 800 }

    TestCase {
        name: "SignInViewStep"; when: windowShown
        function init() { App.language = "en"; App.init(); App.cancelSignIn(); wait(30) }
        function type(text) { for (const ch of text) keyClick(ch) }
        function findIn(item, pred) {
            for (const c of Array.from(item.children).concat(item.contentItem ? [item.contentItem] : [])) {
                if (pred(c)) return c
                const r = findIn(c, pred)
                if (r) return r
            }
            return null
        }
        function test_the_sign_in_page_follows_the_step_state_through_the_whole_flow() {
            App.beginStepwiseSignIn("telegram")
            compare(App.signInState, "step")
            const stepForm = findIn(view, c => c.hasOwnProperty("secret") && c.hasOwnProperty("ready"))
            const choose = findIn(view, c => c.hasOwnProperty("stepwisePicked") || c.hasOwnProperty("backends"))
            verify(stepForm.visible, "the step form shows")
            verify(!choose.visible, "the choice is gone")
            verify(findIn(view, c => c instanceof Text && c.visible && c.text.indexOf("Experimental") === 0), "the notice says it is experimental")
            const f = findIn(stepForm, c => c instanceof TextField)
            f.forceActiveFocus()
            type("+491234567")
            keyClick(Qt.Key_Return)
            compare(App.signInStep, "code")
            type("12345")
            keyClick(Qt.Key_Return)
            compare(App.signInStep, "password")
            verify(f.echoMode === TextInput.Password)
            type("Demo Pass")
            keyClick(Qt.Key_Return)
            compare(App.stepInputs.join("|"), "+491234567|12345|Demo Pass", "the mock saw what was typed, in order")
            compare(App.signInState, "idle", "done: back to the start")
            compare(f.text, "")
        }
        function test_cancel_leaves_the_step_sign_in() {
            App.beginStepwiseSignIn("telegram")
            const cancel = findIn(view, c => c instanceof AppButton && c.text === "Cancel" && c.visible)
            verify(cancel)
            cancel.forceActiveFocus()
            keyClick(Qt.Key_Space)
            compare(App.signInState, "idle")
            compare(App.signInStep, "")
        }
    }
}
