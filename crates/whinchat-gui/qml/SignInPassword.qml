import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Matrix and Mattermost: the address of the server, a user name and a password. The password goes to
// the backend once, with `submitted`, and the field is emptied at once; nothing here keeps it.
ColumnLayout {
    id: root
    signal submitted(string server, string user, string password)
    // Single sign-on in the browser: `provider` is "" when the server chooses.
    signal ssoPicked(string server, string provider)
    property string backend: ""

    // What the server typed above offers (App.ssoJson); only the answer for this address counts.
    readonly property var sso: Util.parseObject(App.ssoJson) || { state: "idle", server: "", providers: [] }
    readonly property bool ssoOffered: sso.state === "ready" && sso.server === server.text.trim()
    function lookUp() {
        const addr = server.text.trim()
        if (backend !== "" && addr !== "" && !(sso.server === addr && sso.state !== "idle"))
            App.discoverSso(backend, addr)
    }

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
        placeholderText: App.tr(root.backend === "teamserver" ? "sign-in-server-placeholder-teamserver" : "sign-in-server-placeholder-matrix", App.revision)
        Accessible.name: App.tr("sign-in-server-label", App.revision)
        inputMethodHints: Qt.ImhUrlCharactersOnly | Qt.ImhNoPredictiveText
        Layout.fillWidth: true
        onAccepted: user.forceActiveFocus()
        onEditingFinished: root.lookUp()
    }
    Txt {
        text: App.tr("sign-in-user-label", App.revision)
        font.bold: true
        Layout.topMargin: Theme.s2
        Layout.fillWidth: true
    }
    InputField {
        id: user
        placeholderText: App.tr(root.backend === "teamserver" ? "sign-in-user-placeholder-teamserver" : "sign-in-user-placeholder", App.revision)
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
        text: App.tr(root.backend === "teamserver" ? "sign-in-password-hint-teamserver" : "sign-in-password-hint", App.revision)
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
    // Single sign-on, only when the server offers it (and the backend can do it).
    Txt {
        visible: root.ssoOffered
        text: App.tr("sign-in-sso-or", App.revision)
        color: Theme.muted
        horizontalAlignment: Text.AlignHCenter
        Layout.topMargin: Theme.s3
        Layout.fillWidth: true
    }
    AppButton {
        visible: root.ssoOffered && root.sso.providers.length === 0
        text: App.tr("sign-in-sso-button", App.revision)
        enabled: !App.busy
        Layout.fillWidth: true
        onClicked: root.ssoPicked(server.text.trim(), "")
    }
    Repeater {
        model: root.ssoOffered ? root.sso.providers : []
        delegate: AppButton {
            required property var modelData
            text: App.trArgs("sign-in-sso-provider", JSON.stringify({ name: modelData.name }), App.revision)
            enabled: !App.busy
            Layout.fillWidth: true
            onClicked: root.ssoPicked(server.text.trim(), modelData.id)
        }
    }
    Txt {
        visible: root.ssoOffered
        text: App.tr("sign-in-sso-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
}
