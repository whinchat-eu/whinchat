import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// A sign-in that asks for one input after the other (Telegram): the phone number, the code
// and, if the account has one, the two-step password. `step` is what App.signInStep names.
// The input goes to the backend once, with `submitted`, and the field is emptied at once;
// nothing here keeps it. Only the password is masked: the phone number and the code are
// short-lived and a person needs to see them to check them.
ColumnLayout {
    id: root
    property string step: App.signInStep
    readonly property bool secret: step === "password"
    signal submitted(string input)

    readonly property bool ready: secret ? field.text !== "" : field.text.trim() !== ""

    function submit() {
        if (!ready || App.busy)
            return
        const value = secret ? field.text : field.text.trim()
        field.clear()
        submitted(value)
    }
    // Leaves nothing behind when the form is hidden, the step changes or the person goes back.
    function wipe() {
        field.clear()
    }
    onVisibleChanged: if (!visible) wipe()
    onStepChanged: {
        wipe()
        if (visible)
            field.forceActiveFocus()
    }

    spacing: Theme.s2

    Txt {
        text: root.step === "phone" ? App.tr("sign-in-step-phone-title", App.revision)
            : root.step === "code" ? App.tr("sign-in-step-code-title", App.revision)
            : App.tr("sign-in-step-password-title", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: root.step === "phone" ? App.tr("sign-in-step-phone-label", App.revision)
            : root.step === "code" ? App.tr("sign-in-step-code-label", App.revision)
            : App.tr("sign-in-step-password-label", App.revision)
        font.bold: true
        Layout.topMargin: Theme.s2
        Layout.fillWidth: true
    }
    InputField {
        id: field
        echoMode: root.secret ? TextInput.Password : TextInput.Normal
        placeholderText: root.step === "phone" ? App.tr("sign-in-step-phone-placeholder", App.revision) : ""
        Accessible.name: root.step === "phone" ? App.tr("sign-in-step-phone-label", App.revision)
            : root.step === "code" ? App.tr("sign-in-step-code-label", App.revision)
            : App.tr("sign-in-step-password-label", App.revision)
        // Nothing of it into a prediction or clipboard history of an input method.
        inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
            | (root.step === "password" ? 0 : Qt.ImhDialableCharactersOnly)
        Layout.fillWidth: true
        onAccepted: root.submit()
    }
    Txt {
        text: root.step === "phone" ? App.tr("sign-in-step-phone-hint", App.revision)
            : root.step === "code" ? App.tr("sign-in-step-code-hint", App.revision)
            : App.tr("sign-in-step-password-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("sign-in-step-note", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    AppButton {
        kind: "primary"
        text: App.tr("sign-in-continue", App.revision)
        enabled: root.ready && !App.busy
        Layout.topMargin: Theme.s2
        onClicked: root.submit()
    }
}
