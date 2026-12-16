import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 500; height: 300
    ColorPicker { id: cp; width: parent.width; current: "#3A6593" }
    SignalSpy { id: picked; target: cp; signalName: "picked" }

    TestCase {
        name: "ColorPicker"; when: windowShown
        function init() { App.load("en"); picked.clear() }
        function findAll(item, pred, out) {
            for (const c of item.children) {
                if (pred(c)) out.push(c)
                findAll(c, pred, out)
            }
            return out
        }

        function test_hex_input() {
            verify(cp.applyHex("#C2570C"))
            compare(picked.count, 1)
            compare(picked.signalArguments[0][0], "#c2570c")
            verify(cp.applyHex("abc"))
            compare(picked.signalArguments[1][0], "#aabbcc")
            verify(!cp.hexInvalid)
        }
        function test_bad_hex_is_rejected() {
            verify(!cp.applyHex("#12"))
            verify(!cp.applyHex("blue"))
            verify(!cp.applyHex("#gggggg"))
            compare(picked.count, 0, "nothing is reported")
            verify(cp.hexInvalid, "the field shows the error")
            verify(cp.applyHex("#1e7d4f"))
            verify(!cp.hexInvalid)
        }
        function test_swatches() {
            const sw = findAll(cp, c => c instanceof Button && c.Accessible.role === Accessible.RadioButton, [])
            compare(sw.length, Theme.accountPalette.length)
            const chosen = sw.filter(s => s.on)
            compare(chosen.length, 1, "the current colour is marked")
            compare(chosen[0].Accessible.name, "#3A6593")
            mouseClick(sw[2])
            compare(picked.count, 1)
            compare(picked.signalArguments[0][0], Theme.accountPalette[2].toLowerCase())
            sw[1].forceActiveFocus()
            keyClick(Qt.Key_Space)
            compare(picked.count, 2, "swatches work from the keyboard")
        }
    }
}
