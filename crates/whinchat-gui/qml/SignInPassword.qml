import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Matrix: the address of the homeserver, a user name and a password. The password goes to
// the backend once, with `submitted`, and the field is emptied at once; nothing here keeps it.
ColumnLayout {
    id: root
    signal submitted(string server, string user, string password)

    readonly property bool ready: server.text.trim() !== "" && user.text.trim() !== "" && password.text !== ""

    function submit() {
        if (!ready || App.busy)
            return
        const pw = password.text
        password.clear()
        submitted(server.text.trim(), user.text.trim(), pw)
    }
    // Leaves nothing behind when the form is hidden or the person goes back.
    function wipe() {
        password.clear()
    }
    onVisibleChanged: if (!visible) wipe()

    spacing: Theme.s2

    Txt {
        text: App.tr("sign-in-server-label", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    InputField {
        id: server
        glyph: "link"
        placeholderText: App.tr("sign-in-server-placeholder-matrix", App.revision)
        Accessible.name: App.tr("sign-in-server-label", App.revision)
        inputMethodHints: Qt.ImhUrlCharactersOnly | Qt.ImhNoPredictiveText
        Layout.fillWidth: true
        onAccepted: user.forceActiveFocus()
    }
    Txt {
        text: App.tr("sign-in-user-label", App.revision)
        font.bold: true
        Layout.topMargin: Theme.s2
        Layout.fillWidth: true
    }
    InputField {
        id: user
        placeholderText: App.tr("sign-in-user-placeholder", App.revision)
        Accessible.name: App.tr("sign-in-user-label", App.revision)
        inputMethodHints: Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
        Layout.fillWidth: true
        onAccepted: password.forceActiveFocus()
    }
    Txt {
        text: App.tr("sign-in-password-label", App.revision)
        font.bold: true
        Layout.topMargin: Theme.s2
        Layout.fillWidth: true
    }
    InputField {
        id: password
        echoMode: TextInput.Password
        inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
        Accessible.name: App.tr("sign-in-password-label", App.revision)
        Layout.fillWidth: true
        onAccepted: root.submit()
    }
    Txt {
        text: App.tr("sign-in-password-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    AppButton {
        kind: "primary"
        text: App.tr("sign-in-password-submit", App.revision)
        enabled: root.ready && !App.busy
        Layout.topMargin: Theme.s2
        onClicked: root.submit()
    }
}
