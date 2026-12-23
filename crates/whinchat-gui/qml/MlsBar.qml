import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The Whinchat-to-Whinchat encryption (MLS, EXPERIMENTAL, docs/mls.md) of one conversation,
// above the composer: what state the session is in and the person's decisions. Nothing is
// encrypted until both sides agreed: the one who starts confirms a dialog, the other one
// accepts the invitation here. Only shown for a one-to-one chat where the feature is on.
Rectangle {
    id: root
    property string accountId
    property string convId
    readonly property string convKey: accountId + "|" + convId
    readonly property var view: parseView(Mls.viewJson)
    readonly property var conv: view.convs && view.convs[convKey] ? view.convs[convKey] : ({ phase: "idle", eligible: false })
    readonly property string phase: conv.phase || "idle"
    readonly property bool broken: ["out-of-step", "restored", "peer-restarted", "ended-by-peer"].indexOf(phase) >= 0
    // The other side's key is blocked in the key manager: no session with it.
    readonly property bool blocked: conv.level === "blocked" && phase === "idle"
    // Switched off (by the person or the policy) while a session holds the chat: nothing is sent
    // in it, and ending the session is the only thing offered.
    readonly property bool off: !Mls.enabled && (phase === "inviting" || phase === "active" || broken
                                                 || (phase === "invited" && conv.crossed === true))
    readonly property bool warn: broken || blocked || off || conv.keyChanged === true || view.status === "unreadable"
    readonly property bool shown: (Mls.enabled || off) && conv.eligible === true && convId !== ""

    function parseView(text) {
        try { return JSON.parse(text || "{}") } catch (e) { return {} }
    }
    function act(name) { Mls.act(root.accountId, root.convId, name) }

    visible: shown
    implicitHeight: shown ? content.implicitHeight + 2 * Theme.s2 : 0
    color: warn ? Theme.warnBg : Theme.card
    border.color: Theme.line
    radius: Theme.radiusM
    Accessible.role: warn ? Accessible.AlertMessage : Accessible.StaticText
    Accessible.name: line.text

    ColumnLayout {
        id: content
        anchors.fill: parent
        anchors.margins: Theme.s2
        spacing: Theme.s1
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.s2
            Icon {
                name: root.warn ? "warning-circle" : (root.phase === "active" ? (root.conv.verified ? "shield-check" : "shield") : "shield")
                size: Theme.px(16)
                color: root.warn ? Theme.warn : (root.phase === "active" && root.conv.verified ? Theme.success : Theme.muted)
            }
            Txt {
                id: line
                objectName: "mlsLine"
                Layout.fillWidth: true
                text: view.status === "unreadable" ? App.tr("mls-bar-unreadable", App.revision)
                    : root.off ? App.tr("mls-bar-off", App.revision)
                    : root.blocked ? App.tr("mls-bar-blocked", App.revision)
                    : App.tr("mls-bar-" + root.phase + (root.phase === "active" ? (root.conv.verified ? "-verified" : "-unverified")
                        : root.phase === "ended-by-peer" && root.conv.required === true ? "-required" : ""), App.revision)
                wrapMode: Text.Wrap
                font.pixelSize: Theme.fontSmall
            }
        }
        Txt {
            Layout.fillWidth: true
            visible: root.phase !== "idle" || root.conv.keyChanged === true
            text: (root.conv.keyChanged === true ? App.tr("mls-bar-key-changed", App.revision) + " " : "")
                + App.tr("mls-experimental", App.revision)
            color: root.conv.keyChanged === true ? Theme.warn : Theme.muted
            wrapMode: Text.Wrap
            font.pixelSize: Theme.fontSmall
        }
        Flow {
            Layout.fillWidth: true
            spacing: Theme.s2
            AppButton {
                objectName: "mlsStart"
                visible: root.phase === "idle" && !root.blocked && view.status !== "unreadable"
                text: App.tr("mls-start", App.revision)
                onClicked: startDialog.open()
            }
            AppButton {
                objectName: "mlsAccept"
                visible: !root.off && (root.phase === "invited" || (root.broken && root.conv.hasOffer === true))
                kind: "primary"
                text: App.tr("mls-accept", App.revision)
                onClicked: root.act("accept")
            }
            AppButton {
                objectName: "mlsDecline"
                visible: !root.off && (root.phase === "invited" || (root.broken && root.conv.hasOffer === true))
                text: App.tr("mls-decline", App.revision)
                onClicked: root.act("decline")
            }
            AppButton {
                objectName: "mlsRebuild"
                visible: !root.off && root.broken && root.conv.hasOffer !== true
                kind: "primary"
                text: App.tr("mls-rebuild", App.revision)
                onClicked: root.act("rebuild")
            }
            AppButton {
                objectName: "mlsVerify"
                visible: !root.off && root.phase === "active"
                text: App.tr("mls-verify", App.revision)
                onClicked: verifyDialog.open()
            }
            AppButton {
                objectName: "mlsEnd"
                visible: (root.off || root.phase !== "idle" && root.phase !== "invited") && root.conv.required !== true
                kind: "ghost"
                text: App.tr(root.phase === "inviting" ? "mls-cancel" : "mls-end", App.revision)
                onClicked: endDialog.open()
            }
            AppButton {
                objectName: "mlsForgetUnreadable"
                visible: view.status === "unreadable"
                text: App.tr("mls-forget-unreadable", App.revision)
                onClicked: forgetDialog.open()
            }
        }
    }

    ConfirmDialog {
        id: forgetDialog
        objectName: "mlsForgetDialog"
        title: App.tr("mls-forget-title", App.revision)
        message: App.tr("mls-forget-body", App.revision)
        confirmText: App.tr("mls-forget-unreadable", App.revision)
        danger: true
        onConfirmed: Mls.forgetUnreadable()
    }

    AppDialog {
        id: startDialog
        objectName: "mlsStartDialog"
        title: App.tr("mls-start-title", App.revision)
        preferredWidth: Theme.px(480)
        Txt {
            text: App.tr("mls-start-body", App.revision)
            wrapMode: Text.Wrap
            Layout.fillWidth: true
        }
        Txt {
            text: App.tr("mls-experimental", App.revision)
            color: Theme.warn
            wrapMode: Text.Wrap
            Layout.fillWidth: true
        }
        RowLayout {
            Layout.alignment: Qt.AlignRight
            spacing: Theme.s2
            AppButton {
                text: App.tr("dialog-cancel", App.revision)
                onClicked: startDialog.close()
            }
            AppButton {
                objectName: "mlsStartConfirm"
                kind: "primary"
                text: App.tr("mls-start-confirm", App.revision)
                onClicked: {
                    startDialog.close()
                    root.act("start")
                }
            }
        }
    }

    AppDialog {
        id: endDialog
        title: App.tr("mls-end-title", App.revision)
        preferredWidth: Theme.px(440)
        Txt {
            text: App.tr("mls-end-body", App.revision)
            wrapMode: Text.Wrap
            Layout.fillWidth: true
        }
        RowLayout {
            Layout.alignment: Qt.AlignRight
            spacing: Theme.s2
            AppButton {
                text: App.tr("dialog-cancel", App.revision)
                onClicked: endDialog.close()
            }
            AppButton {
                kind: "primary"
                text: App.tr("mls-end", App.revision)
                onClicked: {
                    endDialog.close()
                    root.act("end")
                }
            }
        }
    }

    // The safety number, its QR code and the check of what the other side sent. No camera: a
    // code is read by pasting its text. "Mark as verified" is the person's own decision.
    AppDialog {
        id: verifyDialog
        objectName: "mlsVerifyDialog"
        property string result: ""
        readonly property var qr: root.parseView(visible ? Mls.qrJson(root.convKey) : "")
        title: App.tr("mls-verify-title", App.revision)
        preferredWidth: Theme.px(520)
        onAboutToShow: {
            result = ""
            paste.text = ""
        }
        Txt {
            text: App.tr("mls-verify-hint", App.revision)
            wrapMode: Text.Wrap
            color: Theme.muted
            Layout.fillWidth: true
        }
        Txt {
            objectName: "mlsSafetyNumber"
            text: {
                const g = String(root.conv.safetyNumber || "").split(" ")
                const lines = []
                for (let i = 0; i < g.length; i += 4)
                    lines.push(g.slice(i, i + 4).join(" "))
                return lines.join("\n")
            }
            font.family: "monospace"
            font.pixelSize: Theme.fontLarge
            font.bold: true
            Layout.alignment: Qt.AlignHCenter
            Accessible.name: App.tr("mls-safety-number", App.revision) + " " + (root.conv.safetyNumber || "")
        }
        Canvas {
            id: code
            readonly property var rows: verifyDialog.qr.rows || []
            readonly property int quiet: 4
            Layout.alignment: Qt.AlignHCenter
            Layout.preferredWidth: Theme.px(180)
            Layout.preferredHeight: Theme.px(180)
            visible: rows.length > 0
            Accessible.role: Accessible.Graphic
            Accessible.name: App.tr("mls-verify-qr", App.revision)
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
        CopyButton {
            value: root.conv.codeText || ""
            label: App.tr("mls-verify-copy", App.revision)
            enabled: (root.conv.codeText || "") !== ""
        }
        TextField {
            id: paste
            Layout.fillWidth: true
            placeholderText: App.tr("mls-verify-paste", App.revision)
            Accessible.name: placeholderText
        }
        AppButton {
            text: App.tr("mls-verify-check", App.revision)
            enabled: paste.text.trim() !== ""
            onClicked: verifyDialog.result = Mls.checkCode(root.convKey, paste.text)
        }
        Txt {
            objectName: "mlsCheckResult"
            visible: verifyDialog.result !== ""
            text: verifyDialog.result === "" ? "" : App.tr("mls-verify-" + verifyDialog.result, App.revision)
            color: verifyDialog.result === "match" ? Theme.text : Theme.warn
            font.bold: true
            wrapMode: Text.Wrap
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
            Accessible.name: text
        }
        RowLayout {
            Layout.alignment: Qt.AlignRight
            spacing: Theme.s2
            AppButton {
                objectName: "mlsMarkVerified"
                text: App.tr(root.conv.verified ? "mls-verify-unmark" : "mls-verify-mark", App.revision)
                onClicked: Mls.setLevel(root.convKey, root.conv.verified === true ? "seen" : "verified")
            }
            AppButton {
                kind: "primary"
                text: App.tr("dialog-close", App.revision)
                onClicked: verifyDialog.close()
            }
        }
    }
}
