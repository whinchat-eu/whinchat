import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Sets up the key backup of an account (`show(accountId, "enable")`), shows the new recovery
// key once, or restores the keys from a recovery key the person types (`"restore"`). What it
// follows is App.keyBackupJson (docs/gui-contract.md). The recovery key is shown on screen once
// and never stored; it reaches the clipboard only when the person clicks "Copy" and leaves this
// item when the dialog closes.
AppDialog {
    id: root
    property string accountId: ""
    // "enable", "restore" or "key" (the new key is on screen).
    property string mode: "enable"
    // The recovery key while it is shown; "" otherwise.
    property string shownKey: ""
    readonly property var view: Util.parseObject(App.keyBackupJson) || { state: "idle", account: "", working: "", keyWaiting: false, restored: false, error: "" }
    readonly property bool mine: view.account === accountId
    readonly property string working: mine ? view.working : ""
    readonly property string error: mine ? view.error : ""
    readonly property bool restored: mine && view.restored

    title: App.tr(mode === "restore" ? "keybackup-restore-title" : mode === "key" ? "keybackup-key-title" : "keybackup-title", App.revision)
    // The key is shown once: leaving needs the button, not a stray click or Escape.
    closePolicy: mode === "key" ? Popup.NoAutoClose : (Popup.CloseOnEscape | Popup.CloseOnPressOutside)
    showClose: mode !== "key"

    function show(account, kind) {
        accountId = account
        mode = kind
        shownKey = ""
        field.clear()
        open()
    }
    // The key arrives in the core's state; take it (once) as soon as it is there.
    onViewChanged: {
        if (mode === "enable" && view.account === accountId && view.keyWaiting) {
            shownKey = App.takeRecoveryKey(accountId)
            if (shownKey !== "")
                mode = "key"
        }
    }
    onAboutToHide: {
        shownKey = ""
        field.clear()
    }
    onClosed: {
        App.closeKeyBackup()
        App.refreshKeyBackup(accountId)
    }

    Txt {
        visible: root.mode === "enable"
        text: App.tr("keybackup-enable-text", App.revision)
        Layout.fillWidth: true
    }
    Txt {
        visible: root.mode === "key"
        text: App.tr("keybackup-key-note", App.revision)
        Layout.fillWidth: true
    }
    Rectangle {
        visible: root.mode === "key"
        color: Theme.card
        radius: Theme.radiusM
        border.color: Theme.outline
        Layout.fillWidth: true
        implicitHeight: keyText.implicitHeight + 2 * Theme.s3
        Txt {
            id: keyText
            anchors.fill: parent
            anchors.margins: Theme.s3
            text: root.shownKey
            font.family: "monospace"
            font.pixelSize: Theme.fontLarge
            font.bold: true
            wrapMode: Text.WordWrap
            horizontalAlignment: Text.AlignHCenter
            Accessible.name: text
        }
    }
    CopyButton {
        visible: root.mode === "key"
        value: root.shownKey
        label: App.tr("keybackup-key-copy", App.revision)
        Layout.alignment: Qt.AlignHCenter
    }
    Txt {
        visible: root.mode === "restore" && !root.restored
        text: App.tr("keybackup-restore-text", App.revision)
        Layout.fillWidth: true
    }
    InputField {
        id: field
        visible: root.mode === "restore" && !root.restored
        echoMode: TextInput.Password
        inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
        placeholderText: App.tr("keybackup-restore-field", App.revision)
        Accessible.name: App.tr("keybackup-restore-field", App.revision)
        enabled: root.working === ""
        Layout.fillWidth: true
        onAccepted: restore.clicked()
    }
    Txt {
        visible: root.working !== ""
        text: App.tr("keybackup-working-" + root.working, App.revision)
        Layout.fillWidth: true
    }
    Txt {
        visible: root.restored
        text: App.tr("keybackup-restored", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    Txt {
        visible: root.error !== ""
        text: root.error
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
            visible: root.mode === "enable" || (root.mode === "restore" && !root.restored)
            text: App.tr("keybackup-cancel", App.revision)
            onClicked: root.close()
        }
        AppButton {
            visible: root.mode === "enable"
            kind: "primary"
            text: App.tr("keybackup-enable", App.revision)
            enabled: root.working === ""
            onClicked: App.enableKeyBackup(root.accountId)
        }
        AppButton {
            id: restore
            visible: root.mode === "restore" && !root.restored
            kind: "primary"
            text: App.tr("keybackup-restore-go", App.revision)
            enabled: root.working === "" && field.text.trim() !== ""
            onClicked: {
                App.restoreKeyBackup(root.accountId, field.text)
                field.clear()
            }
        }
        AppButton {
            visible: root.mode === "key"
            kind: "primary"
            text: App.tr("keybackup-key-done", App.revision)
            onClicked: root.close()
        }
        AppButton {
            visible: root.restored
            kind: "primary"
            text: App.tr("keybackup-close", App.revision)
            onClicked: root.close()
        }
    }
}
