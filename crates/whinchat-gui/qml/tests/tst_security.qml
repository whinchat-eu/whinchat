import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 600; height: 700
    SecurityDialog { id: dlg }
    SecurityIcon { id: icon; level: "encrypted" }
    SecurityIcon { id: decor; level: "e2e"; interactive: false; y: 100 }

    SignalSpy { id: clicked; target: icon; signalName: "clicked" }

    TestCase {
        name: "Security"; when: windowShown
        function init() { App.language = "en"; App.init(); App.theme = "light" }

        function rows(section) { return section.rows.map(r => r.label + "=" + r.value) }

        function test_quantum_details() {
            dlg.details = Util.parseObject(App.securityDetails("corp:alpha", "c1"))
            compare(dlg.level, "quantum")
            const s = dlg.sections
            compare(s.length, 2)
            verify(rows(s[0]).indexOf("Encryption protocol=TLS 1.3") >= 0)
            verify(rows(s[0]).indexOf("Key exchange=X25519MLKEM768") >= 0)
            verify(rows(s[0]).indexOf("Post-quantum cryptography=Yes") >= 0)
            verify(rows(s[0]).indexOf("Server=chat.example.invalid") >= 0)
            verify(rows(s[1]).indexOf("End-to-end encryption=Yes") >= 0)
            verify(rows(s[1]).indexOf("Verification of the other side=Verified") >= 0)
        }
        function test_missing_values_stay_unknown() {
            // e2e without a method, and a transport without TLS details: nothing is invented
            dlg.details = { level: "e2e", known: true,
                transport: { secure: true, tlsVersion: null, keyExchange: null, postQuantum: false, host: "" },
                e2e: { enabled: true, method: null, postQuantum: false, verification: "unverified" }, policy: {} }
            const s = dlg.sections
            verify(rows(s[0]).indexOf("Encryption protocol=Unknown") >= 0)
            verify(rows(s[0]).indexOf("Key exchange=Unknown") >= 0)
            verify(rows(s[0]).indexOf("Post-quantum cryptography=No") >= 0)
            compare(rows(s[0]).filter(r => r.startsWith("Server")).length, 0, "no host, no row")
            verify(rows(s[1]).indexOf("Method=Unknown") >= 0)
            verify(rows(s[1]).indexOf("Verification of the other side=Not verified") >= 0)
        }
        function test_network_settings_are_named_only_when_set() {
            dlg.details = { level: "encrypted", known: true,
                transport: { secure: true, tlsVersion: "TLS 1.3", keyExchange: "X25519", postQuantum: false, host: "" },
                e2e: null, policy: {}, network: { ownAuthorities: 0, proxy: "off" } }
            compare(dlg.sections.length, 1, "nothing set, no block")
            dlg.details = { level: "encrypted", known: true,
                transport: { secure: true, tlsVersion: "TLS 1.3", keyExchange: "X25519", postQuantum: false, host: "" },
                e2e: null, policy: {}, network: { ownAuthorities: 2, proxy: "manual" } }
            const s = dlg.sections
            compare(s.length, 2)
            compare(s[1].title, "Network settings")
            verify(rows(s[1]).indexOf("Additional certificate authorities=2") >= 0)
            verify(rows(s[1]).indexOf("Proxy=Set in Whinchat") >= 0)
        }
        function test_nothing_reported() {
            dlg.details = Util.parseObject(App.securityDetails("talk:delta", ""))
            compare(dlg.level, "unknown")
            compare(dlg.sections.length, 1)
            compare(dlg.sections[0].rows.length, 0)
            verify(dlg.sections[0].note.indexOf("did not report") >= 0)
        }
        function test_unprotected_shows_no_tls_rows() {
            dlg.details = Util.parseObject(App.securityDetails("talk:gamma", ""))
            compare(dlg.level, "unprotected")
            const s = dlg.sections
            compare(rows(s[0]).filter(r => r.startsWith("Encryption protocol")).length, 0)
            verify(s[0].note.indexOf("not encrypted") >= 0)
            compare(s[s.length - 1].title, "Your decision", "the allowed policy is mentioned")
        }
        function test_no_details_no_sections() {
            dlg.details = null
            compare(dlg.sections.length, 0)
            compare(dlg.level, "unknown")
        }

        function test_icon_names_and_tooltips() {
            const expect = { unprotected: "Unprotected", encrypted: "Encrypted", e2e: "End-to-end encrypted",
                             quantum: "Quantum-safe", unknown: "Unknown" }
            for (const l in expect) {
                icon.level = l
                compare(icon.label, expect[l])
                compare(icon.Accessible.name, expect[l])
                verify(icon.ToolTip.text.startsWith(expect[l] + "\n"), "tooltip has the label and a sentence")
                verify(icon.hint.length > 10)
            }
            App.setLanguage("de")
            icon.level = "unprotected"
            compare(icon.label, "Ungeschützt")
            compare(icon.hint, "Nachrichten werden unverschlüsselt übertragen.")
        }
        function test_icon_is_a_keyboard_operable_button() {
            icon.level = "e2e"
            icon.forceActiveFocus()
            verify(icon.activeFocus)
            compare(icon.focusPolicy, Qt.StrongFocus)
            keyClick(Qt.Key_Space)
            compare(clicked.count, 1, "space activates")
            keyClick(Qt.Key_Return)
            compare(clicked.count, 2, "Enter activates")
            compare(decor.focusPolicy, Qt.NoFocus, "the small icon in a list row is not a tab stop")
        }
        function test_show_asks_the_app() {
            dlg.show("corp:beta", "", "Demo Beta")
            compare(dlg.level, "encrypted")
            compare(dlg.subject, "Demo Beta")
            verify(dlg.visible)
            dlg.close()
        }
    }
}
