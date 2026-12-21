import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "PgpUtil.js" as PgpUtil

// Asks for the passphrase of an own key or the PIN of a token. What is typed goes to the
// core and is kept in memory for a short time only (never on disk, never in a log).
AppDialog {
    id: root
    property string fingerprint
    // `passphrase` or `pin`.
    property string kind: "passphrase"
    property bool wrong: false
    // The question was set off by the core (sending), not by a message: Cancel tells the core.
    property bool fromCore: false
    readonly property bool pin: kind === "pin"

    title: App.tr(pin ? "pgp-secret-title-pin" : "pgp-secret-title-passphrase", App.revision)
    preferredWidth: Theme.px(420)

    function ask(fp, k, wasWrong) {
        fingerprint = fp
        kind = k
        wrong = wasWrong
        open()
    }
    function submit() {
        if (field.text === "")
            return
        Pgp.provideSecret(fingerprint, field.text)
        field.clear()
        fromCore = false
        close()
    }
    onAboutToShow: field.clear()
    onOpened: field.forceActiveFocus()
    onClosed: {
        field.clear()
        if (fromCore)
            Pgp.cancelPrompt()
        fromCore = false
    }

    Txt {
        text: App.tr(root.pin ? "pgp-secret-text-pin" : "pgp-secret-text-passphrase", App.revision)
        Layout.fillWidth: true
    }
    Txt {
        text: PgpUtil.spaced(root.fingerprint)
        color: Theme.muted
        font.family: "monospace"
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        Accessible.name: App.tr("pgp-fingerprint", App.revision) + " " + text
    }
    Txt {
        visible: root.wrong
        text: App.tr("pgp-secret-wrong", App.revision)
        color: Theme.danger
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    InputField {
        id: field
        echoMode: TextInput.Password
        inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
        maximumLength: 512
        Accessible.name: App.tr(root.pin ? "pgp-secret-title-pin" : "pgp-secret-title-passphrase", App.revision)
        Layout.fillWidth: true
        onAccepted: root.submit()
    }
    Txt {
        text: App.tr("pgp-secret-kept", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.s2
        Item { Layout.fillWidth: true }
        AppButton {
            text: App.tr("dialog-cancel", App.revision)
            onClicked: root.close()
        }
        AppButton {
            kind: "primary"
            text: App.tr("pgp-secret-ok", App.revision)
            enabled: field.text !== ""
            onClicked: root.submit()
        }
    }
}
