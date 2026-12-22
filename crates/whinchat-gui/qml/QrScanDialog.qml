import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Dialogs
import QtQuick.Layouts
import eu.whinchat.app
import "PgpUtil.js" as PgpUtil

// Reads a QR code for the key comparison (docs/keys-and-trust.md). `openCamera()`: the camera
// opens with this dialog and closes with it, when the window is minimised or hidden, and on the
// lock and the panic lock; nothing opens it otherwise. `openFile()`: a picture file instead, no
// camera. Frames and pictures are read by the decoder process (sandboxed); only the text of a
// code of this program comes back, and only a code of a `wanted` kind is handed on (`scanned`).
AppDialog {
    id: root
    objectName: "qrScanDialog"
    // "camera" or "file".
    property string mode: "camera"
    // The kinds of codes this dialog takes: "key" (OpenPGP comparison) or "mls" (safety number).
    property var wanted: ["key"]
    property var scan: ({})
    property string startError: ""
    property bool cameraOn: false
    property int frame: 0
    readonly property bool otherKind: (scan.kind === "key" || scan.kind === "mls") && wanted.indexOf(scan.kind) < 0
    signal scanned(string kind, string text)

    title: App.tr("qr-scan-title", App.revision)
    preferredWidth: Theme.px(480)

    function openCamera() {
        mode = "camera"
        open()
    }
    function openFile() {
        mode = "file"
        open()
        files.createObject(root).open()
    }
    function poll() {
        try {
            scan = JSON.parse(CallDevices.scanPoll())
        } catch (e) {
            scan = ({})
        }
        frame++
        if (wanted.indexOf(scan.kind) >= 0 && scan.text) {
            const kind = scan.kind, text = scan.text
            close()
            scanned(kind, text)
            return
        }
        if (mode === "camera" && scan.scanning)
            cameraOn = true
        // The core closed the camera (window hidden, lock): the dialog goes too.
        else if (mode === "camera" && cameraOn && !scan.scanning)
            close()
    }

    onAboutToShow: {
        scan = ({})
        cameraOn = false
        startError = mode === "camera" ? CallDevices.scanStart() : ""
    }
    onClosed: {
        CallDevices.scanStop()
        cameraOn = false
    }
    Connections {
        target: Privacy
        function onLockedChanged() { if (Privacy.locked) root.close() }
    }
    Timer {
        interval: 200
        repeat: true
        running: root.visible
        onTriggered: root.poll()
    }
    Component {
        id: files
        FileDialog {
            title: App.tr("qr-scan-file", App.revision)
            nameFilters: [App.tr("qr-scan-pictures", App.revision) + " (*.png *.jpg *.jpeg *.gif *.webp)"]
            onAccepted: {
                CallDevices.scanFile(PgpUtil.localPath(selectedFile))
                destroy()
            }
            onRejected: destroy()
        }
    }

    Txt {
        objectName: "qrScanHint"
        text: App.tr(root.mode === "camera" ? "qr-scan-hint" : "qr-file-hint", App.revision)
        Layout.fillWidth: true
    }
    Image {
        objectName: "qrScanPreview"
        visible: root.mode === "camera" && root.cameraOn
        source: visible ? CallDevices.previewUrl(root.frame) : ""
        cache: false
        fillMode: Image.PreserveAspectFit
        Layout.fillWidth: true
        // Smaller in a low window, so the buttons stay in sight.
        Layout.preferredHeight: Math.min(Theme.px(220), (Overlay.overlay ? Overlay.overlay.height : 800) * 0.3)
        Accessible.role: Accessible.Graphic
        Accessible.name: App.tr("qr-scan-preview", App.revision)
    }
    Txt {
        objectName: "qrScanStatus"
        text: root.startError !== "" ? App.tr(root.startError, App.revision)
            : root.scan.error ? App.tr(root.scan.error, App.revision)
            : root.scan.kind === "other" ? App.tr("qr-error-other", App.revision)
            : root.otherKind ? App.tr("qr-error-kind", App.revision)
            : root.mode === "file" && root.scan.busy ? App.tr("qr-reading", App.revision)
            : ""
        visible: text !== ""
        color: root.scan.busy ? Theme.muted : Theme.warn
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
    }
    // A Flow, not a row: in a small window a long button goes to a second line.
    Flow {
        id: buttons
        Layout.fillWidth: true
        spacing: Theme.s2
        Item {
            height: 1
            width: Math.max(0, buttons.width - 1 - fileButton.width - closeButton.width - 2 * buttons.spacing)
        }
        AppButton {
            id: fileButton
            objectName: "qrScanFile"
            text: App.tr("qr-scan-file", App.revision)
            onClicked: {
                CallDevices.scanStop()
                root.cameraOn = false
                root.startError = ""
                root.mode = "file"
                files.createObject(root).open()
            }
        }
        AppButton {
            id: closeButton
            objectName: "qrScanClose"
            kind: "primary"
            text: App.tr("dialog-close", App.revision)
            onClicked: root.close()
        }
    }
}
