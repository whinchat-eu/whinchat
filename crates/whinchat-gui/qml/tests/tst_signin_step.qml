import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 600; height: 700
    SignInStep { id: form; width: 480 }

    SignalSpy { id: submitted; target: form; signalName: "submitted" }
    SignalSpy { id: resend; target: form; signalName: "resendRequested" }

    TestCase {
        name: "SignInStep"; when: windowShown
        function init() { App.language = "en"; App.init(); App.signInStep = "phone"; submitted.clear(); resend.clear(); App.signInInfo = ""; wait(30) }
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

        function test_the_password_hint_is_shown_as_plain_text() {
            App.signInInfo = JSON.stringify({ hint: "<b>pet</b> name", resendAt: 0 })
            App.signInStep = "password"
            wait(30)
            verify(texts().indexOf("Your hint: ") >= 0)
            verify(texts().indexOf("<b>pet</b> name") >= 0, "shown as typed, not as markup")
            App.signInInfo = ""
            wait(30)
            verify(texts().indexOf("Your hint") < 0, "no hint, no line")
        }
        function test_the_code_can_be_asked_for_again_once_telegram_allows_it() {
            App.signInStep = "code"
            App.signInInfo = JSON.stringify({ hint: "", resendAt: Date.now() + 3000 })
            wait(30)
            verify(texts().indexOf("You can ask Telegram for a new code in") >= 0)
            verify(!resend.count, "nothing yet")
            App.signInInfo = JSON.stringify({ hint: "", resendAt: Date.now() - 1 })
            wait(1100)
            verify(texts().indexOf("You can ask Telegram for a new code in") < 0)
            let found = null
            const walk = it => { for (const c of it.children) { if (c instanceof AppButton && c.visible && c.text === "Send the code again") found = c; walk(c) } }
            walk(form)
            verify(found, "the button is there")
            mouseClick(found)
            compare(resend.count, 1)
            compare(submitted.count, 0, "asking again is not an input")
        }
        function test_no_resend_without_a_countdown() {
            App.signInStep = "code"
            App.signInInfo = ""
            wait(30)
            verify(texts().indexOf("Send the code again") < 0)
        }
    }
}
