import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The password form of Matrix and Mattermost: the texts of the backend, the focus order with Enter,
// and a password that is handed over once and then gone.
Item {
    width: 360; height: 700
    SignInPassword { id: matrix; width: 320; backend: "matrix" }
    SignInPassword { id: mm; width: 320; backend: "teamserver" }
    SignalSpy { id: spy; target: mm; signalName: "submitted" }

    TestCase {
        name: "SignInPassword"; when: windowShown
        function init() { App.language = "en"; App.load("en"); App.init(); spy.clear() }
        function fields(root) {
            const out = []
            const walk = it => {
                if (it.placeholderText !== undefined || it.echoMode !== undefined) out.push(it)
                for (const c of it.children) walk(c)
            }
            walk(root)
            return out
        }
        function texts(root) {
            const out = []
            const walk = it => { if (it instanceof Text && it.visible) out.push(it.text); for (const c of it.children) walk(c) }
            walk(root)
            return out.join("|")
        }

        function test_each_backend_has_its_own_placeholder_and_hint() {
            const m = fields(matrix)[0], t = fields(mm)[0]
            verify(m.placeholderText !== t.placeholderText)
            compare(t.placeholderText, "mattermost.example.org")
            compare(fields(mm)[1].placeholderText, "name or e-mail address", "no Matrix address form for Mattermost")
            compare(fields(matrix)[1].placeholderText, "@name:example.org or name")
            verify(texts(mm).indexOf("Mattermost server") >= 0, "the hint names Mattermost")
            verify(texts(mm).indexOf("[token]") >= 0, "and the token way")
            verify(texts(matrix).indexOf("Mattermost") < 0)
        }
        function test_the_texts_exist_in_german_and_french() {
            for (const lang of ["de", "fr"]) {
                App.setLanguage(lang)
                const t = texts(mm)
                verify(t.indexOf("sign-in-") < 0 && t.indexOf("Mattermost") >= 0, lang + ": " + t)
            }
            App.setLanguage("en")
        }
        function test_enter_goes_on_and_the_password_is_handed_over_once() {
            const f = fields(mm)
            f[0].forceActiveFocus()
            f[0].text = "mm.example.invalid"
            keyClick(Qt.Key_Return)
            verify(f[1].activeFocus, "Enter in the server field goes to the user")
            f[1].text = "demo"
            keyClick(Qt.Key_Return)
            verify(f[2].activeFocus, "and then to the password")
            f[2].text = "secret"
            keyClick(Qt.Key_Return)
            compare(spy.count, 1)
            compare(JSON.stringify(Array.from(spy.signalArguments[0])), JSON.stringify(["mm.example.invalid", "demo", "secret"]))
            compare(f[2].text, "", "the field is empty at once")
        }
    }
}
