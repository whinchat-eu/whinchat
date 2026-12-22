import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The scan dialog of a QR code (mock CallDevices: no camera, no decoder): the camera opens with
// the dialog and closes with it, on the lock and when the core stops it; only a code of the
// wanted kind is handed on; other codes and errors are said; keys, names, a small window.
Item {
    id: top
    width: 360; height: 600

    QrScanDialog {
        id: dlg
        property var got: []
        onScanned: (kind, text) => got = got.concat([kind + "|" + text])
    }
    KeyVerifyDialog {
        id: cmp
        key: ({ fingerprint: "0123456789ABCDEF0123456789ABCDEF01234567", user_ids: ["Demo Bob <bob@example.invalid>"], trust: "seen" })
    }

    TestCase {
        name: "QrScan"; when: windowShown
        readonly property string code: "whinchat-key:1?fp=0123456789ABCDEF0123456789ABCDEF01234567"
        function init() {
            App.language = "en"; App.load("en")
            Privacy.locked = false
            CallDevices.calls = []
            CallDevices.scanStartError = ""
            CallDevices.scanResult = ({})
            CallDevices.scanning = false
            dlg.got = []
        }
        function cleanup() {
            dlg.close()
            cmp.close()
            wait(20)
        }
        function find(item, name) {
            if (!item) return null
            if (item.objectName === name) return item
            for (const c of item.children) {
                const r = find(c, name)
                if (r) return r
            }
            return null
        }
        function called(name) { return CallDevices.calls.filter(c => c.name === name).length }
        function openCamera() {
            dlg.openCamera()
            tryVerify(() => dlg.opened, 1000)
            tryVerify(() => dlg.cameraOn, 1000)
        }

        function test_the_camera_opens_with_the_dialog_and_closes_with_it() {
            compare(called("scanStart"), 0, "nothing before the dialog")
            openCamera()
            compare(called("scanStart"), 1)
            verify(find(dlg.contentItem, "qrScanPreview").visible)
            dlg.close()
            tryVerify(() => !dlg.visible, 1000)
            verify(called("scanStop") >= 1)
            verify(!CallDevices.scanning)
        }
        function test_a_key_code_is_handed_on_and_the_dialog_closes() {
            openCamera()
            CallDevices.scanResult = { kind: "key", text: code }
            tryVerify(() => !dlg.visible, 1000)
            compare(dlg.got, ["key|" + code])
            verify(!CallDevices.scanning, "the camera is closed")
        }
        function test_other_codes_are_said_and_not_handed_on() {
            openCamera()
            CallDevices.scanResult = { kind: "other", text: "" }
            tryCompare(find(dlg.contentItem, "qrScanStatus"), "text", App.tr("qr-error-other"), 1000)
            verify(dlg.visible)
            CallDevices.scanResult = { kind: "mls", text: "whinchat-mls:1?sn=" + "1".repeat(60) }
            tryCompare(find(dlg.contentItem, "qrScanStatus"), "text", App.tr("qr-error-kind"), 1000)
            compare(dlg.got, [])
        }
        function test_the_lock_and_a_hidden_window_close_it() {
            openCamera()
            Privacy.locked = true
            tryVerify(() => !dlg.visible, 1000)
            verify(!CallDevices.scanning)
            Privacy.locked = false
            openCamera()
            // The core stopped the camera (the window was minimised): the dialog goes too.
            CallDevices.scanning = false
            tryVerify(() => !dlg.visible, 1000)
        }
        function test_a_camera_that_does_not_open_says_why() {
            CallDevices.scanStartError = "calldev-error-none"
            dlg.openCamera()
            tryVerify(() => dlg.opened, 1000)
            compare(find(dlg.contentItem, "qrScanStatus").text, App.tr("calldev-error-none"))
            verify(!find(dlg.contentItem, "qrScanPreview").visible)
            verify(find(dlg.contentItem, "qrScanFile").visible, "the picture file is the way out")
        }
        function test_a_picture_file_needs_no_camera() {
            dlg.mode = "file"
            dlg.open()
            tryVerify(() => dlg.opened, 1000)
            compare(called("scanStart"), 0)
            CallDevices.scanResult = { busy: true }
            tryCompare(find(dlg.contentItem, "qrScanStatus"), "text", App.tr("qr-reading"), 1000)
            CallDevices.scanResult = { error: "qr-error-none" }
            tryCompare(find(dlg.contentItem, "qrScanStatus"), "text", App.tr("qr-error-none"), 1000)
            CallDevices.scanResult = { kind: "key", text: code }
            tryVerify(() => !dlg.visible, 1000)
            compare(dlg.got, ["key|" + code])
        }
        function test_keys_names_and_a_small_window_in_german() {
            App.setLanguage("de")
            openCamera()
            verify(dlg.width <= top.width)
            const box = dlg.contentItem
            for (const n of ["qrScanHint", "qrScanPreview", "qrScanFile", "qrScanClose"]) {
                const it = find(box, n)
                verify(it && it.visible, n + " " + it + " " + (it ? it.visible + " " + it.width : ""))
                const p = it.mapToItem(box, 0, 0)
                verify(p.x >= 0 && p.x + it.width <= box.width + 1, n + " inside")
                verify(n === "qrScanHint" || (it.Accessible.name || it.text).length > 0, n)
            }
            compare(dlg.title, "Code scannen")
            keyClick(Qt.Key_Escape)
            tryVerify(() => !dlg.visible, 1000)
            verify(!CallDevices.scanning, "Esc closes the camera too")
            App.setLanguage("en")
        }
        function test_the_comparison_dialog_scans_and_checks_the_code() {
            cmp.open()
            tryVerify(() => cmp.opened, 1000)
            const b = find(cmp.contentItem, "keysVerifyScan")
            verify(b && b.text.length > 0 && b.Accessible.description.length > 0)
            b.clicked()
            tryVerify(() => cmp.scanDialog.cameraOn, 1000)
            CallDevices.scanResult = { kind: "key", text: code }
            tryVerify(() => !cmp.scanDialog.visible, 1000)
            compare(cmp.pasteField.text, code)
            verify(Pgp.calls.some(c => String(c).indexOf("checkPayload") >= 0 || (c.name || "") === "checkPayload"), JSON.stringify(Pgp.calls))
        }
    }
}
