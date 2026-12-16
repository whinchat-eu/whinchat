import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Device verification of an account by comparing emoji (Matrix). `show(accountId)` opens it;
// what it shows follows App.verifyJson (docs/gui-contract.md). Closing the dialog ends a
// verification that still runs. Only the account's own other devices are verified here.
AppDialog {
    id: root
    property string accountId: ""
    readonly property var view: Util.parseObject(App.verifyJson) || { state: "idle", account: "", emojis: [], reason: "", error: "" }
    // The dialog shows the verification of its own account only.
    readonly property string phase: view.account === accountId || view.state === "idle" ? view.state : "idle"
    readonly property bool running: ["starting", "waiting", "requested", "ready", "emojis", "confirmed"].indexOf(phase) >= 0
    readonly property bool over: phase === "done" || phase === "cancelled" || phase === "failed"

    title: App.tr("verify-title", App.revision)

    function show(account) {
        accountId = account
        open()
    }
    onClosed: App.closeVerification()

    Txt {
        visible: root.phase === "idle"
        text: App.tr("verify-intro", App.revision)
        Layout.fillWidth: true
    }
    Txt {
        visible: root.phase === "idle"
        text: App.tr("verify-limits", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        visible: root.phase !== "idle"
        text: App.tr("verify-state-" + root.phase, App.revision)
        font.bold: root.phase === "done"
        Layout.fillWidth: true
        Accessible.role: root.phase === "failed" ? Accessible.AlertMessage : Accessible.StaticText
    }
    // The seven emoji, with their names for people who cannot see them.
    Flow {
        id: emojis
        visible: root.phase === "emojis"
        spacing: Theme.s3
        Layout.fillWidth: true
        Repeater {
            model: root.phase === "emojis" ? root.view.emojis : []
            delegate: ColumnLayout {
                required property var modelData
                spacing: 2
                Accessible.role: Accessible.StaticText
                Accessible.name: modelData.description
                Txt {
                    text: modelData.symbol
                    font.pixelSize: Theme.px(36)
                    horizontalAlignment: Text.AlignHCenter
                    Layout.alignment: Qt.AlignHCenter
                }
                Txt {
                    text: modelData.description
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    horizontalAlignment: Text.AlignHCenter
                    Layout.alignment: Qt.AlignHCenter
                }
            }
        }
    }
    Txt {
        visible: root.phase === "cancelled" && root.view.reason !== ""
        text: App.trArgs("verify-reason", JSON.stringify({ reason: root.view.reason }), App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        visible: root.view.error !== ""
        text: root.view.error
        color: Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        spacing: Theme.s2
        Item { Layout.fillWidth: true }
        AppButton {
            visible: root.phase === "idle" || (root.over && root.phase !== "done")
            kind: "primary"
            text: App.tr(root.phase === "idle" ? "verify-start" : "verify-retry", App.revision)
            enabled: !App.busy
            onClicked: App.startVerification(root.accountId)
        }
        AppButton {
            visible: root.phase === "requested"
            kind: "primary"
            text: App.tr("verify-accept", App.revision)
            enabled: !App.busy
            onClicked: App.acceptVerification(root.accountId)
        }
        AppButton {
            visible: root.phase === "emojis"
            kind: "primary"
            text: App.tr("verify-match", App.revision)
            enabled: !App.busy
            onClicked: App.confirmVerification(root.accountId, true)
        }
        AppButton {
            visible: root.phase === "emojis"
            kind: "danger"
            text: App.tr("verify-no-match", App.revision)
            enabled: !App.busy
            onClicked: App.confirmVerification(root.accountId, false)
        }
        AppButton {
            visible: root.running && root.phase !== "emojis"
            text: App.tr("verify-cancel", App.revision)
            onClicked: App.cancelVerification(root.accountId)
        }
        AppButton {
            visible: !root.running
            text: App.tr("verify-close", App.revision)
            onClicked: root.close()
        }
    }
}
