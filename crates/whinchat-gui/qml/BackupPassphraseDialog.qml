import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The passphrase of an encrypted settings file. To write one (`confirm`) it is asked twice and has
// to be long enough (`App.passphraseStrength`, the core checks it again); to open one it only
// has to be given. The text is cleared whenever the dialog closes. `errorKey` is a failure of the
// last try (`wrong-passphrase`), shown under the field. `costMib` > 0: the file's key needs that
// much memory (more than 256 MiB), and the person has to allow it before it is opened.
AppDialog {
    id: root
    property bool confirm: false
    property int costMib: 0
    readonly property alias cost: costBox
    property string errorKey: ""
    property string fileName: ""
    readonly property alias field: first
    readonly property alias again: second
    readonly property int strength: App.passphraseStrength(first.text)
    readonly property bool matches: !confirm || second.text === first.text
    readonly property bool ready: confirm ? (strength >= 2 && matches) : (first.text !== "" && costBox.ok)
    // True from "OK" until the dialog opens again: a close after it is not a refusal.
    property bool submitted: false
    signal passphraseChosen(string passphrase, bool costAgreed)

    title: App.tr(confirm ? "settings-io-pass-title-export" : "settings-io-pass-title-import", App.revision)
    preferredWidth: Theme.px(460)

    function ask() {
        open()
    }
    function submit() {
        if (!ready)
            return
        const value = first.text
        const agreed = costBox.agreed
        submitted = true
        close()
        passphraseChosen(value, agreed)
    }

    onAboutToShow: {
        submitted = false
        first.text = ""
        second.text = ""
    }
    onOpened: first.forceActiveFocus()
    onClosed: {
        first.text = ""
        second.text = ""
    }

    Txt {
        visible: root.fileName !== ""
        text: root.fileName
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr(root.confirm ? "settings-io-pass-hint-export" : "settings-io-pass-hint-import", App.revision)
        Layout.fillWidth: true
    }
    CostWarning {
        id: costBox
        mib: root.confirm ? 0 : root.costMib
    }
    InputField {
        id: first
        objectName: "passphrase"
        echoMode: TextInput.Password
        passwordMaskDelay: 0
        inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
        placeholderText: App.tr("settings-io-pass-label", App.revision)
        Accessible.name: App.tr("settings-io-pass-label", App.revision)
        Layout.fillWidth: true
        invalid: root.errorKey !== ""
        onAccepted: root.confirm ? second.forceActiveFocus() : root.submit()
    }
    Txt {
        objectName: "strength"
        visible: root.confirm && first.text !== ""
        text: App.tr("settings-io-pass-strength-" + root.strength, App.revision)
        color: root.strength >= 2 ? Theme.text : Theme.danger
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        Accessible.role: Accessible.StaticText
        Accessible.name: text
    }
    InputField {
        id: second
        objectName: "passphraseAgain"
        visible: root.confirm
        echoMode: TextInput.Password
        passwordMaskDelay: 0
        inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
        placeholderText: App.tr("settings-io-pass-again", App.revision)
        Accessible.name: App.tr("settings-io-pass-again", App.revision)
        Layout.fillWidth: true
        invalid: text !== "" && !root.matches
        onAccepted: root.submit()
    }
    Txt {
        objectName: "mismatch"
        visible: root.confirm && second.text !== "" && !root.matches
        text: App.tr("settings-io-pass-mismatch", App.revision)
        color: Theme.danger
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
    }
    Txt {
        objectName: "error"
        visible: root.errorKey !== ""
        text: root.errorKey === "" ? "" : App.tr("settings-io-error-" + root.errorKey, App.revision)
        color: Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        spacing: Theme.s2
        Item { Layout.fillWidth: true }
        AppButton {
            objectName: "passCancel"
            text: App.tr("dialog-cancel", App.revision)
            onClicked: root.close()
        }
        AppButton {
            objectName: "passOk"
            kind: "primary"
            text: App.tr(root.confirm ? "settings-io-pass-ok-export" : "settings-io-pass-ok-import", App.revision)
            enabled: root.ready
            onClicked: root.submit()
        }
    }
}
