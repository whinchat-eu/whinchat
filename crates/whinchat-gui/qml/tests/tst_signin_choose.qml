import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 600; height: 700
    SignInChoose { id: sc; width: 480 }
    SignalSpy { id: picked; target: sc; signalName: "picked" }

    TestCase {
        name: "SignInChoose"; when: windowShown
        function init() { App.language = "en"; App.init(); sc.reset(); picked.clear(); find(c => c instanceof CheckBox).checked = false; wait(50) }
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
            compare(cards.join("|"), "Microsoft Teams|Nextcloud Talk")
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
            const field = find(c => c instanceof TextField)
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
