import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 600; height: 700
    SignInChoose { id: sc; width: 480 }
    SignalSpy { id: picked; target: sc; signalName: "picked" }
    SignalSpy { id: passwordPicked; target: sc; signalName: "passwordPicked" }
    SignalSpy { id: stepwisePicked; target: sc; signalName: "stepwisePicked" }

    TestCase {
        name: "SignInChoose"; when: windowShown
        function init() { App.language = "en"; App.init(); sc.reset(); picked.clear(); passwordPicked.clear(); stepwisePicked.clear(); find(c => c instanceof CheckBox).checked = false; wait(50) }
        function find(pred, item) {
            for (const c of (item || sc).children) {
                if (pred(c)) return c
                const r = find(pred, c)
                if (r) return r
            }
            return null
        }

        function test_two_backends_start_with_the_choice() {
            compare(sc.current, null)
            const cards = []
            const walk = it => { for (const c of it.children) { if (c.hasOwnProperty("hint") && c.hasOwnProperty("glyph") && c.visible) cards.push(c.title); walk(c) } }
            walk(sc)
            compare(cards.join("|"), "Microsoft Teams|Nextcloud Talk|Matrix|Telegram")
        }
        function test_teams_asks_for_the_kind() {
            sc.choose("corp")
            wait(50)
            compare(picked.count, 0)
            const personal = find(c => c.hasOwnProperty("hint") && c.title === "Personal account")
            verify(personal.visible)
            mouseClick(personal)
            compare(picked.count, 1)
            compare(Array.from(picked.signalArguments[0]).join("|"), "corp|personal|true|", "the window flow is the default")
            const work = find(c => c.hasOwnProperty("hint") && c.title === "Work account")
            work.forceActiveFocus()
            keyClick(Qt.Key_Return)
            compare(picked.count, 2, "cards work from the keyboard")
            compare(picked.signalArguments[1][1], "work")
        }
        function test_device_code_option() {
            sc.choose("corp")
            wait(50)
            const box = find(c => c instanceof CheckBox)
            verify(box.visible)
            box.checked = true
            mouseClick(find(c => c.hasOwnProperty("hint") && c.title === "Work account"))
            compare(picked.signalArguments[0][2], false, "device code: not the browser flow")
        }
        function test_talk_asks_for_the_server() {
            sc.choose("talk")
            wait(50)
            compare(picked.count, 0)
            const field = find(c => c instanceof TextField && c.visible)
            verify(field.visible)
            const go = find(c => c instanceof AppButton && c.text === "Continue")
            verify(!go.enabled, "no address, no way on")
            field.forceActiveFocus()
            for (const ch of "  cloud.example.invalid ") keyClick(ch)
            verify(go.enabled)
            keyClick(Qt.Key_Return)
            compare(picked.count, 1)
            compare(Array.from(picked.signalArguments[0]).join("|"), "talk||true|cloud.example.invalid")
        }
        function test_matrix_asks_for_server_user_and_password() {
            sc.choose("matrix")
            wait(50)
            const form = find(c => c.hasOwnProperty("ready") && c.hasOwnProperty("submit"))
            verify(form.visible)
            const fields = []
            const walk = it => { for (const c of it.children) { if (c instanceof TextField) fields.push(c); walk(c) } }
            walk(form)
            compare(fields.length, 3, "server, user name, password")
            verify(fields[2].echoMode === TextInput.Password, "the password is masked")
            const go = find(c => c instanceof AppButton && c.text === "Sign in")
            verify(!go.enabled, "nothing typed, no way on")
            fields[0].forceActiveFocus()
            for (const ch of " matrix.example.invalid ") keyClick(ch)
            keyClick(Qt.Key_Return)
            verify(fields[1].activeFocus, "Return moves on to the user name")
            for (const ch of "demo") keyClick(ch)
            keyClick(Qt.Key_Return)
            for (const ch of "Demo Pass") keyClick(ch)
            verify(go.enabled)
            keyClick(Qt.Key_Return)
            compare(passwordPicked.count, 1)
            compare(Array.from(passwordPicked.signalArguments[0]).join("|"), "matrix|matrix.example.invalid|demo|Demo Pass")
            compare(picked.count, 0, "not the plain sign-in")
            compare(fields[2].text, "", "the form keeps no password")
            verify(!go.enabled)
        }
        function test_only_telegram_is_marked_experimental() {
            const marked = []
            const walk = it => { for (const c of it.children) { if (c.hasOwnProperty("hint") && c.hasOwnProperty("experimental") && c.visible && c.experimental) marked.push(c.title); walk(c) } }
            walk(sc)
            compare(marked.join("|"), "Telegram")
            const tag = find(c => c instanceof Text && c.visible && c.text === "Experimental")
            verify(tag, "the card carries the word")
        }
        function test_telegram_starts_the_stepwise_sign_in_at_once() {
            sc.choose("telegram")
            compare(stepwisePicked.count, 1)
            compare(stepwisePicked.signalArguments[0][0], "telegram")
            compare(picked.count, 0, "not the plain sign-in")
            compare(passwordPicked.count, 0)
        }
        function test_talk_has_no_password_form() {
            sc.choose("talk")
            wait(50)
            verify(!find(c => c.hasOwnProperty("ready") && c.hasOwnProperty("submit")).visible)
        }
        function test_back_to_the_choice() {
            sc.choose("talk")
            wait(50)
            const back = find(c => c instanceof AppButton && c.text === "Choose another service")
            verify(back.visible)
            mouseClick(back)
            compare(sc.current, null)
        }
    }
}
