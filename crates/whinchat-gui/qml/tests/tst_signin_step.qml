import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 600; height: 700
    SignInStep { id: form; width: 480 }

    SignalSpy { id: submitted; target: form; signalName: "submitted" }

    TestCase {
        name: "SignInStep"; when: windowShown
        function init() { App.language = "en"; App.init(); App.signInStep = "phone"; submitted.clear(); wait(30) }
        function type(text) { for (const ch of text) keyClick(ch) }
        function field() {
            const walk = it => { for (const c of it.children) { if (c instanceof TextField) return c; const r = walk(c); if (r) return r } return null }
            return walk(form)
        }
        function button() {
            const walk = it => { for (const c of it.children) { if (c instanceof AppButton) return c; const r = walk(c); if (r) return r } return null }
            return walk(form)
        }
        function texts() {
            const out = []
            const walk = it => { for (const c of it.children) { if (c instanceof Text && c.visible) out.push(c.text); walk(c) } }
            walk(form)
            return out.join("|")
        }

        function test_phone_step_shows_the_number_and_hands_it_over_once() {
            verify(texts().indexOf("Telegram: your phone number") >= 0)
            const f = field()
            verify(f.echoMode === TextInput.Normal, "the number is shown so it can be checked")
            verify(!button().enabled, "nothing typed, no way on")
            f.forceActiveFocus()
            type(" +49 123 4567890 ")
            verify(button().enabled)
            keyClick(Qt.Key_Return)
            compare(submitted.count, 1)
            compare(submitted.signalArguments[0][0], "+49 123 4567890", "trimmed")
            compare(f.text, "", "the form keeps nothing")
            verify(!button().enabled)
            keyClick(Qt.Key_Return)
            compare(submitted.count, 1, "an empty field is not sent")
        }
        function test_code_step() {
            App.signInStep = "code"
            wait(30)
            verify(texts().indexOf("Telegram: the code") >= 0)
            field().forceActiveFocus()
            type("12345")
            mouseClick(button())
            compare(submitted.signalArguments[0][0], "12345")
        }
        function test_password_step_is_masked_and_untrimmed() {
            App.signInStep = "password"
            wait(30)
            verify(texts().indexOf("Telegram: your password") >= 0)
            const f = field()
            verify(f.echoMode === TextInput.Password, "masked")
            verify((f.inputMethodHints & Qt.ImhSensitiveData) !== 0, "no prediction")
            f.forceActiveFocus()
            type(" Demo Pass ")
            keyClick(Qt.Key_Return)
            compare(submitted.signalArguments[0][0], " Demo Pass ", "a password is sent as typed")
            compare(f.text, "")
        }
        function test_a_changed_step_empties_the_field() {
            field().forceActiveFocus()
            type("+49")
            App.signInStep = "code"
            wait(30)
            compare(field().text, "", "nothing carries over from one step to the next")
        }
        function test_hiding_the_form_empties_it() {
            App.signInStep = "password"
            wait(30)
            field().forceActiveFocus()
            type("secret")
            form.visible = false
            compare(field().text, "")
            form.visible = true
        }
    }
}
