import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Verification by comparing emoji (Matrix): another device of the account (`show(accountId)`)
// or another person (`show(accountId, personId)`). What it shows follows App.verifyJson
// (docs/gui-contract.md). Closing the dialog ends a verification that still runs. Nothing is
// accepted or confirmed without a click: the request, the emoji and the answer are the person's.
AppDialog {
    id: root
    property string accountId: ""
    // The person this dialog is about; "" for another device of the own account.
    property string person: ""
    readonly property bool aboutPerson: person !== ""
    readonly property var view: Util.parseObject(App.verifyJson) || { state: "idle", account: "", emojis: [], reason: "", error: "" }
    // The dialog shows the verification of its own account only.
    readonly property string phase: (view.account === accountId && (view.with || "") === person) || view.state === "idle" ? view.state : "idle"
    // The text of a state: the person's own wording where it names them.
    readonly property var personPhases: ["waiting", "requested", "emojis", "confirmed", "done"]
    readonly property string stateText: aboutPerson && personPhases.indexOf(phase) >= 0
        ? App.trArgs("verify-person-" + phase, JSON.stringify({ person: person }), App.revision)
        : App.tr("verify-state-" + phase, App.revision)
    readonly property bool running: ["starting", "waiting", "requested", "ready", "emojis", "confirmed"].indexOf(phase) >= 0
    readonly property bool over: phase === "done" || phase === "cancelled" || phase === "failed"

    title: App.tr(aboutPerson ? "verify-person-title" : "verify-title", App.revision)

    function show(account, personId) {
        accountId = account
        person = personId || ""
        open()
    }
    onClosed: App.closeVerification()

    Txt {
        visible: root.phase === "idle"
        text: root.aboutPerson ? App.trArgs("verify-person-intro", JSON.stringify({ person: root.person }), App.revision)
                               : App.tr("verify-intro", App.revision)
        Layout.fillWidth: true
    }
    Txt {
        visible: root.phase === "idle" && !root.aboutPerson
        text: App.tr("verify-limits", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        visible: root.phase !== "idle"
        text: root.stateText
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
            onClicked: root.aboutPerson ? App.startPersonVerification(root.accountId, root.person)
                                        : App.startVerification(root.accountId)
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
            text: App.tr(root.phase === "requested" ? "verify-decline" : "verify-cancel", App.revision)
            onClicked: App.cancelVerification(root.accountId)
        }
        AppButton {
            visible: !root.running
            text: App.tr("verify-close", App.revision)
            onClicked: root.close()
        }
    }
}
