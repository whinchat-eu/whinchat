import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Settings of one account: label, abbreviation, colour, area, protection, sign out.
// Shows the row of AccountsModel it is given (`model`).
SettingsPage {
    id: root
    required property var model
    readonly property string accountId: model.accountId
    readonly property bool isNew: App.lastAddedAccount === accountId
    signal back
    signal dataSheetRequested(string accountId)

    // A request of another device waits for this account (App.verifyJson).
    readonly property var verifyView: Util.parseObject(App.verifyJson) || ({ state: "idle", account: "" })
    readonly property bool verifyPending: verifyView.state === "requested" && verifyView.account === accountId

    // The key backup of this account (App.keyBackupJson), when the backend has one.
    readonly property var backupView: Util.parseObject(App.keyBackupJson) || ({ state: "idle", account: "", working: "" })
    readonly property bool backupMine: backupView.account === accountId
    readonly property string backupState: backupMine && backupView.state !== "idle" ? backupView.state : "checking"
    Component.onCompleted: if (model.capKeyBackup === true) App.refreshKeyBackup(accountId)

    function closePopups() {
        keyBackup.close()
        verify.close()
        allow.close()
        signOut.close()
        security.close()
        calendar.closePopups()
    }

    title: model.label

    SecurityDialog {
        id: security
    }
    AllowUnprotectedDialog {
        id: allow
    }
    VerifyDialog {
        id: verify
    }
    KeyBackupDialog {
        id: keyBackup
    }
    ConfirmDialog {
        id: signOut
        title: App.tr("account-sign-out-title", App.revision)
        message: App.trArgs("account-sign-out-text", JSON.stringify({ account: root.model.label }), App.revision)
        confirmText: App.tr("account-sign-out", App.revision)
        danger: true
        onConfirmed: App.signOut(root.accountId)
    }

    AppButton {
        kind: "ghost"
        glyph: "caret-left"
        text: App.tr("settings-page-accounts", App.revision)
        onClicked: root.back()
    }
    Txt {
        visible: root.isNew
        text: App.tr("account-suggested", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }

    // The state of the account's background program comes first: when it is stopped, nothing else matters.
    ProcessSection {
        model: root.model
        Layout.fillWidth: true
    }
    ColumnLayout {
        spacing: Theme.s2
        Layout.fillWidth: true
        Txt { text: App.tr("account-label", App.revision); font.bold: true; Layout.fillWidth: true }
        CommitField {
            value: root.model.label
            maximumLength: 64
            Accessible.name: App.tr("account-label", App.revision)
            Layout.fillWidth: true
            onCommitted: text => App.renameAccount(root.accountId, text)
        }
        Txt {
            text: App.trArgs("account-backend-name", JSON.stringify({ name: root.model.name }), App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
    }
    ColumnLayout {
        spacing: Theme.s2
        Layout.fillWidth: true
        Txt { text: App.tr("account-abbr", App.revision); font.bold: true; Layout.fillWidth: true }
        CommitField {
            value: root.model.abbr
            maximumLength: 3
            Accessible.name: App.tr("account-abbr", App.revision)
            Layout.preferredWidth: Theme.px(120)
            onCommitted: text => App.setAccountAbbr(root.accountId, text)
        }
        Txt {
            text: App.tr("account-abbr-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
    }
    ColumnLayout {
        spacing: Theme.s2
        Layout.fillWidth: true
        Txt { text: App.tr("account-color", App.revision); font.bold: true; Layout.fillWidth: true }
        ColorPicker {
            current: root.model.color
            Layout.fillWidth: true
            onPicked: color => App.setAccountColor(root.accountId, color)
        }
    }
    ChoiceRow {
        Layout.fillWidth: true
        title: App.tr("account-area", App.revision)
        current: root.model.areaId
        choices: [{ value: "", label: App.tr("account-area-none", App.revision) }]
        onPicked: value => App.setAccountArea(root.accountId, value)
        Repeater {
            model: AreasModel
            delegate: ChoiceButton {
                required property string areaId
                required property string name
                label: name
                on: areaId === root.model.areaId
                onClicked: App.setAccountArea(root.accountId, areaId)
            }
        }
    }

    Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.line }
    Txt { text: App.tr("account-protection", App.revision); font.bold: true; Layout.fillWidth: true }
    RowLayout {
        spacing: Theme.s3
        Layout.fillWidth: true
        SecurityIcon {
            level: root.model.level
            showLabel: true
            onClicked: security.show(root.accountId, "", root.model.label)
        }
        Txt {
            text: App.tr("account-state-" + root.model.state, App.revision)
            color: root.model.state === "blocked" ? Theme.danger : Theme.muted
            Layout.fillWidth: true
        }
    }
    Txt {
        visible: root.model.state === "blocked"
        text: root.model.errorText
        color: Theme.danger
        Layout.fillWidth: true
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("account-allow-unprotected", App.revision)
        hint: App.tr("account-allow-unprotected-hint", App.revision)
        value: root.model.allowUnprotected
        onToggledTo: on => on ? allow.ask(root.accountId, root.model.label) : App.setAllowUnprotected(root.accountId, false)
    }
    // Calls: candidates of the other side in a private network (default off).
    SwitchRow {
        objectName: "callsPrivatePeers"
        Layout.fillWidth: true
        visible: root.model.capCalls === true
        label: App.tr("account-calls-private-peers", App.revision)
        hint: App.tr("account-calls-private-peers-hint", App.revision)
        value: root.model.callsPrivatePeers === true
        onToggledTo: on => App.setCallsPrivatePeers(root.accountId, on)
    }

    Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.line; visible: root.model.capPresence }
    StatusSyncCard {
        model: root.model
        Layout.fillWidth: true
    }

    Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.line; visible: root.model.capCalendar }
    CalendarSyncCard {
        id: calendar
        model: root.model
        Layout.fillWidth: true
    }

    ColumnLayout {
        visible: root.model.capVerification === true
        spacing: Theme.s2
        Layout.fillWidth: true
        Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.line }
        Txt {
            text: App.tr("account-verify-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Txt {
            visible: root.verifyPending
            text: App.tr("account-verify-pending", App.revision)
            font.bold: true
            Layout.fillWidth: true
        }
        AppButton {
            glyph: "check"
            text: App.tr("account-verify", App.revision)
            onClicked: verify.show(root.accountId)
        }
    }

    ColumnLayout {
        visible: root.model.capKeyBackup === true
        spacing: Theme.s2
        Layout.fillWidth: true
        Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.line }
        Txt {
            text: App.tr("keybackup-title", App.revision)
            font.bold: true
            Layout.fillWidth: true
        }
        Txt {
            text: App.tr("keybackup-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Txt {
            text: App.tr("keybackup-state-" + root.backupState, App.revision)
            Layout.fillWidth: true
        }
        Flow {
            spacing: Theme.s2
            Layout.fillWidth: true
            AppButton {
                visible: root.backupState === "disabled"
                glyph: "shield"
                text: App.tr("keybackup-enable", App.revision)
                onClicked: keyBackup.show(root.accountId, "enable")
            }
            AppButton {
                visible: root.backupState === "incomplete"
                glyph: "shield"
                text: App.tr("keybackup-restore", App.revision)
                onClicked: keyBackup.show(root.accountId, "restore")
            }
        }
    }

    Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.line }
    Flow {
        spacing: Theme.s2
        Layout.fillWidth: true
        AppButton {
            text: App.tr("account-data-sheet", App.revision)
            onClicked: root.dataSheetRequested(root.accountId)
        }
        AppButton {
            glyph: "sign-out"
            text: App.tr("account-sign-out", App.revision)
            Accessible.name: App.trArgs("accounts-sign-out-named", JSON.stringify({ name: root.model.label }), App.revision)
            onClicked: signOut.open()
        }
    }
}
