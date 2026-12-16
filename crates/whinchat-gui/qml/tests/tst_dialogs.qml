import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 700; height: 600
    ConfirmDialog {
        id: wipe
        title: "t"
        message: "m"
        confirmText: "Go"
        requireWord: "DELETE"
        danger: true
    }
    ConfirmDialog { id: plain; title: "t"; message: "m"; confirmText: "Yes" }
    AllowUnprotectedDialog { id: allow }
    PromptDialog { id: prompt; title: "Name"; label: "Name"; okText: "OK" }
    CommitField { id: field; width: 200; value: "Old" }

    SignalSpy { id: wiped; target: wipe; signalName: "confirmed" }
    SignalSpy { id: asked; target: plain; signalName: "confirmed" }
    SignalSpy { id: named; target: prompt; signalName: "accepted" }
    SignalSpy { id: committed; target: field; signalName: "committed" }

    TestCase {
        name: "Dialogs"; when: windowShown
        function init() { App.language = "en"; App.init(); wiped.clear(); asked.clear(); named.clear(); committed.clear() }
        function cleanup() { wipe.close(); plain.close(); allow.close(); prompt.close() }
        function type(text) { for (const ch of text) keyClick(ch) }
        // Operates a button the way a keyboard user does.
        function press(button) {
            verify(button)
            button.forceActiveFocus()
            keyClick(Qt.Key_Space)
        }
        function findButton(item, text) {
            for (const c of item.children) {
                if (c instanceof AppButton && c.text === text) return c
                const r = findButton(c, text)
                if (r) return r
            }
            return null
        }

        function test_word_gate() {
            wipe.open()
            tryCompare(wipe, "opened", true)
            const go = findButton(wipe.contentItem, "Go")
            verify(go)
            verify(!go.enabled, "locked until the word is typed")
            type("delet")
            verify(!go.enabled, "an incomplete word does not unlock")
            type("e")
            verify(go.enabled, "any case works")
            type("x")
            verify(!go.enabled, "a longer text locks again")
            keyClick(Qt.Key_Backspace)
            keyClick(Qt.Key_Return)
            compare(wiped.count, 1, "Enter confirms once the word is right")
            tryCompare(wipe, "visible", false)
        }
        function test_cancel_does_not_confirm() {
            plain.open()
            tryCompare(plain, "opened", true)
            press(findButton(plain.contentItem, "Cancel"))
            compare(asked.count, 0)
            tryCompare(plain, "visible", false)
            plain.open()
            tryCompare(plain, "opened", true)
            press(findButton(plain.contentItem, "Yes"))
            compare(asked.count, 1)
        }
        function test_escape_closes_without_confirming() {
            plain.open()
            tryCompare(plain, "opened", true)
            keyClick(Qt.Key_Escape)
            tryCompare(plain, "visible", false)
            compare(asked.count, 0)
        }

        function test_allow_unprotected_needs_the_warning() {
            const a = App.accountOf("talk:delta")
            compare(a.state, "blocked")
            allow.ask("talk:delta", "Demo Delta")
            tryCompare(allow, "opened", true)
            verify(allow.message.indexOf("Demo Delta") >= 0, "names the account")
            compare(App.accountOf("talk:delta").state, "blocked", "nothing happens before the confirmation")
            press(findButton(allow.contentItem, "Cancel"))
            compare(App.accountOf("talk:delta").allowUnprotected, false)
            allow.ask("talk:delta", "Demo Delta")
            tryCompare(allow, "opened", true)
            press(findButton(allow.contentItem, "Allow anyway"))
            const b = App.accountOf("talk:delta")
            compare(b.allowUnprotected, true)
            compare(b.state, "connected")
            compare(b.level, "unprotected", "the icon stays unprotected")
        }

        function test_prompt_trims_and_rejects_empty() {
            prompt.ask("")
            tryCompare(prompt, "opened", true)
            keyClick(Qt.Key_Return)
            compare(named.count, 0, "empty name is not accepted")
            type("  Hobby ")
            keyClick(Qt.Key_Return)
            compare(named.count, 1)
            compare(named.signalArguments[0][0], "Hobby")
        }

        function test_commit_field() {
            field.forceActiveFocus()
            field.selectAll()
            type("New")
            keyClick(Qt.Key_Return)
            compare(committed.count, 1)
            compare(committed.signalArguments[0][0], "New")
            field.forceActiveFocus()
            field.selectAll()
            keyClick(Qt.Key_Delete)
            keyClick(Qt.Key_Return)
            compare(committed.count, 1, "empty text is not reported")
            compare(field.text, "Old", "and the field goes back to the value")
        }
    }
}
