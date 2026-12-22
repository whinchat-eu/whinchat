import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The switch "Calls: allow peers in the local network" on the account page: only for an account
// that can call, off by default, and it reaches App.setCallsPrivatePeers.
Item {
    id: scene
    width: 800; height: 900
    function model(extra) {
        return Object.assign({ accountId: "corp:alpha", label: "Demo Alpha", name: "Demo Alpha", abbr: "DA", color: "#3A6593",
                               areaId: "", level: "encrypted", state: "connected", errorText: "", allowUnprotected: false,
                               capPresence: false, capVerification: false, capKeyBackup: false, capCalendar: false, capCalls: true,
                               callsPrivatePeers: false,
                               syncOut: false, syncIn: false, processState: "", processText: "", processTip: "",
                               processRestarts: 0, sandboxSummary: "" }, extra)
    }
    Component { id: detailComponent; AccountDetail { width: 560 } }

    TestCase {
        name: "CallsPrivatePeers"; when: windowShown
        function init() { App.language = "en"; App.init() }
        function findSwitch(item) {
            for (const c of item.children) {
                if (c instanceof SwitchRow && c.label === "Calls: allow peers in the local network") return c
                const r = findSwitch(c)
                if (r) return r
            }
            return null
        }
        function test_the_switch_is_off_and_reaches_the_core() {
            const d = createTemporaryObject(detailComponent, scene, { model: scene.model({}) })
            const sw = findSwitch(d)
            verify(sw, "the switch exists")
            verify(sw.visible && !sw.checked, "shown and off by default")
            verify(sw.hint.indexOf("private network") >= 0)
            let got = null
            sw.toggledTo.connect(on => got = on)
            sw.forceActiveFocus()
            keyClick(Qt.Key_Space)
            compare(got, true)
        }
        function test_an_account_that_cannot_call_has_no_switch() {
            const d = createTemporaryObject(detailComponent, scene, { model: scene.model({ capCalls: false }) })
            const sw = findSwitch(d)
            verify(!sw || !sw.visible)
        }
        function test_the_mock_keeps_the_value() {
            App.setCallsPrivatePeers("corp:alpha", true)
            const a = App.accounts.find(x => x.accountId === "corp:alpha")
            verify(a && a.callsPrivatePeers === true)
        }
    }
}
