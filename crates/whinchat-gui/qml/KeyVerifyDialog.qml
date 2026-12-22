import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Dialogs
import QtQuick.Layouts
import eu.whinchat.app
import "PgpUtil.js" as PgpUtil

// Comparing a key's fingerprint with its owner: the fingerprint in groups of four, a QR code of
// the fingerprint and name, and the check of what the other side sent. A code is read by
// pasting its text, opening a text file, or scanning it (QrScanDialog: the camera, or a
// picture file, read in the decoder process). Checking changes nothing; "Mark as verified" is
// the person's own decision.
AppDialog {
    id: root
    // One key of the view (`contacts` or `own`).
    property var key: ({})
    readonly property var qr: PgpUtil.parse(root.visible ? Pgp.qrJson(key.fingerprint || "") : "")
    readonly property var notice: (PgpUtil.parse(Pgp.viewJson).notice) || null
    readonly property bool checked: notice !== null && String(notice.kind).indexOf("payload-") === 0
    readonly property bool isOwn: key.kind !== undefined
    readonly property alias pasteField: paste
    readonly property alias scanDialog: scanner

    title: App.tr("keys-verify-title", App.revision)
    preferredWidth: Theme.px(560)

    onAboutToShow: {
        paste.text = ""
        Pgp.dismissNotice()
    }
    onClosed: Pgp.dismissNotice()

    Component {
        id: fileDialog
        FileDialog {
            title: App.tr("pgp-choose-file", App.revision)
            onAccepted: {
                Pgp.checkPayloadFile(PgpUtil.localPath(selectedFile))
                destroy()
            }
            onRejected: destroy()
        }
    }

    QrScanDialog {
        id: scanner
        wanted: ["key"]
        onScanned: (kind, text) => {
            paste.text = text
            Pgp.checkPayload(text)
        }
    }

    Txt {
        text: (root.key.user_ids && root.key.user_ids.length > 0) ? root.key.user_ids.join(", ") : App.tr("pgp-key-no-name", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr(root.isOwn ? "keys-verify-own-hint" : "keys-verify-hint", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    // The fingerprint in groups of four, five groups to a line, so it can be read aloud.
    Txt {
        objectName: "fingerprintGroups"
        text: {
            const g = PgpUtil.spaced(root.key.fingerprint).split(" ")
            const lines = []
            for (let i = 0; i < g.length; i += 5)
                lines.push(g.slice(i, i + 5).join(" "))
            return lines.join("\n")
        }
        font.family: "monospace"
        font.pixelSize: Theme.fontLarge
        font.bold: true
        Layout.fillWidth: true
        Accessible.name: App.tr("pgp-fingerprint", App.revision) + " " + PgpUtil.spaced(root.key.fingerprint)
    }
    Canvas {
        id: code
        objectName: "qrCode"
        readonly property var rows: root.qr.rows || []
        readonly property int quiet: 4
        Layout.alignment: Qt.AlignHCenter
        Layout.preferredWidth: Theme.px(200)
        Layout.preferredHeight: Theme.px(200)
        visible: rows.length > 0
        Accessible.role: Accessible.Graphic
        Accessible.name: App.tr("keys-verify-qr", App.revision)
        onRowsChanged: requestPaint()
        onPaint: {
            const ctx = getContext("2d")
            ctx.reset()
            ctx.fillStyle = "#ffffff"
            ctx.fillRect(0, 0, width, height)
            const n = rows.length
            if (n === 0)
                return
            const cell = Math.floor(Math.min(width, height) / (n + 2 * quiet))
            const off = Math.floor((Math.min(width, height) - cell * n) / 2)
            ctx.fillStyle = "#000000"
            for (let y = 0; y < n; y++)
                for (let x = 0; x < n; x++)
                    if (rows[y].charAt(x) === "1")
                        ctx.fillRect(off + x * cell, off + y * cell, cell, cell)
        }
    }
    Txt {
        visible: code.rows.length === 0
        text: App.tr("keys-verify-no-qr", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    RowLayout {
        spacing: Theme.s2
        CopyButton {
            value: root.qr.payload || ""
            label: App.tr("keys-verify-copy", App.revision)
            enabled: (root.qr.payload || "") !== ""
            Accessible.name: App.tr("keys-verify-copy", App.revision)
        }
    }

    Txt {
        text: App.tr("keys-verify-paste-title", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("keys-verify-paste-hint", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    ScrollView {
        Layout.fillWidth: true
        Layout.preferredHeight: Theme.px(70)
        TextArea {
            id: paste
            wrapMode: TextEdit.WrapAnywhere
            selectByMouse: true
            font.family: "monospace"
            color: Theme.text
            background: Rectangle { color: Theme.card; border.color: Theme.outline; radius: Theme.radiusM }
            Accessible.name: App.tr("keys-verify-paste-title", App.revision)
        }
    }
    Flow {
        Layout.fillWidth: true
        spacing: Theme.s2
        AppButton {
            text: App.tr("keys-verify-check", App.revision)
            enabled: paste.text.trim() !== ""
            onClicked: Pgp.checkPayload(paste.text)
        }
        AppButton {
            text: App.tr("keys-verify-check-file", App.revision)
            onClicked: fileDialog.createObject(root).open()
        }
        AppButton {
            objectName: "keysVerifyScan"
            glyph: "video-camera"
            text: App.tr("keys-verify-scan", App.revision)
            Accessible.description: App.tr("qr-scan-hint", App.revision)
            onClicked: scanner.openCamera()
        }
        AppButton {
            objectName: "keysVerifyScanFile"
            text: App.tr("keys-verify-scan-file", App.revision)
            Accessible.description: App.tr("qr-file-hint", App.revision)
            onClicked: scanner.openFile()
        }
    }
    Txt {
        objectName: "payloadResult"
        visible: root.checked
        // What matters is whether the code names THIS key; the core only says what it read.
        readonly property bool invalid: root.checked && root.notice.kind === "payload-invalid"
        readonly property bool same: root.checked && !invalid && root.notice.fingerprint === root.key.fingerprint
        text: !root.checked ? "" : invalid ? App.tr("pgp-notice-payload-invalid", App.revision)
            : App.trArgs(same ? "keys-verify-same" : "keys-verify-different", JSON.stringify({ email: root.notice.detail || "" }), App.revision)
        color: same ? Theme.text : Theme.warn
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
    }

    // A Flow, not a row: in a small window the long words of the buttons wrap into a second line.
    Flow {
        id: buttons
        Layout.fillWidth: true
        spacing: Theme.s2
        Item {
            // The room that is left pushes the buttons to the right.
            height: 1
            width: Math.max(0, buttons.width - 1 - closeButton.width - buttons.spacing
                - (markButton.visible ? markButton.width + buttons.spacing : 0))
        }
        AppButton {
            id: markButton
            visible: !root.isOwn
            text: App.tr("keys-verify-mark", App.revision)
            enabled: root.key.trust !== "verified"
            onClicked: Pgp.setTrustLevel(root.key.fingerprint, "verified")
        }
        AppButton {
            id: closeButton
            kind: "primary"
            text: App.tr("dialog-close", App.revision)
            onClicked: root.close()
        }
    }
}
