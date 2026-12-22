import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Dialogs
import QtQuick.Layouts
import eu.whinchat.app
import "PgpUtil.js" as PgpUtil

// The forms of the key manager that need a typed value: a new key, a new expiry, a revocation,
// the passphrase-protected backup, its restore, a pasted key and a revocation certificate.
// `mode`: generate, renew, revoke, backup, restore, paste or revocation. The passphrases are
// cleared whenever the dialog closes; the core checks every limit again.
AppDialog {
    id: root
    property string mode: "generate"
    property string fingerprint: ""
    property string filePath: ""
    property int days: 365
    readonly property bool askName: mode === "generate"
    readonly property bool askDays: mode === "generate" || mode === "renew"
    readonly property bool askPass: mode !== "paste" && mode !== "revocation"
    readonly property bool askAgain: mode === "generate" || mode === "backup"
    readonly property bool askText: mode === "paste" || mode === "revocation"
    readonly property bool askFile: mode === "backup" || mode === "restore" || mode === "revocation"
    // The core refuses fewer than 12 characters; "good" in the strength hint is level 2.
    readonly property bool passOk: pass.text.length >= 12 && (!askAgain || (App.passphraseStrength(pass.text) >= 2 && again.text === pass.text))
    readonly property bool ready: {
        if (askName && who.text.trim() === "")
            return false
        if (askPass && (askAgain ? !passOk : pass.text === ""))
            return false
        if (mode === "restore")
            return filePath !== "" && cost.ok
        if (mode === "backup")
            return filePath !== "" && keyPass.text !== ""
        if (askText)
            return paste.text.trim() !== "" || filePath !== ""
        return true
    }
    readonly property alias nameField: who
    readonly property alias passField: pass
    readonly property alias keyPassField: keyPass
    readonly property alias confirmButton: ok
    readonly property alias costBox: cost

    title: App.tr("keys-form-" + mode + "-title", App.revision)
    preferredWidth: Theme.px(520)

    function ask(newMode, fp) {
        mode = newMode
        fingerprint = fp || ""
        open()
    }
    function submit() {
        if (!ready)
            return
        const secret = pass.text
        switch (mode) {
        case "generate": Pgp.generateKey(who.text, secret, days); break
        case "renew": Pgp.renewKey(fingerprint, secret, days); break
        case "revoke": Pgp.revokeKey(fingerprint, secret); break
        case "backup": Pgp.backupKey(fingerprint, filePath, secret, keyPass.text); break
        case "restore": Pgp.restoreKey(filePath, secret, cost.agreed); break
        case "paste": Pgp.importText(paste.text, "public"); break
        case "revocation":
            if (paste.text.trim() !== "")
                Pgp.applyRevocation(paste.text)
            else
                Pgp.applyRevocationFile(filePath)
            break
        }
        close()
    }
    function chooseFile() {
        fileDialog.createObject(root, { fileMode: mode === "backup" ? FileDialog.SaveFile : FileDialog.OpenFile }).open()
    }

    onAboutToShow: {
        who.text = ""
        keyPass.text = ""
        pass.text = ""
        again.text = ""
        paste.text = ""
        filePath = ""
        days = 365
    }
    onOpened: (askName ? who : askText ? paste : mode === "backup" ? keyPass : pass).forceActiveFocus()
    onClosed: {
        keyPass.text = ""
        pass.text = ""
        again.text = ""
        paste.text = ""
    }

    Component {
        id: fileDialog
        FileDialog {
            title: App.tr("pgp-choose-file", App.revision)
            onAccepted: {
                root.filePath = PgpUtil.localPath(selectedFile)
                destroy()
            }
            onRejected: destroy()
        }
    }

    Txt {
        text: App.tr("keys-form-" + root.mode + "-text", App.revision)
        color: root.mode === "revoke" ? Theme.warn : Theme.text
        font.bold: root.mode === "revoke"
        Layout.fillWidth: true
    }
    InputField {
        id: who
        visible: root.askName
        placeholderText: App.tr("keys-form-name", App.revision)
        Accessible.name: App.tr("keys-form-name", App.revision)
        Layout.fillWidth: true
        maximumLength: 256
        onAccepted: pass.forceActiveFocus()
    }
    ChoiceRow {
        visible: root.askDays
        Layout.fillWidth: true
        title: App.tr("keys-form-valid", App.revision)
        current: String(root.days)
        choices: [
            { value: "365", label: App.tr("keys-form-valid-1y", App.revision) },
            { value: "730", label: App.tr("keys-form-valid-2y", App.revision) },
            { value: "0", label: App.tr("keys-form-valid-never", App.revision) }
        ]
        onPicked: v => root.days = parseInt(v)
    }
    // A backup locks the copy in the file again (for other programs): it needs the key's own
    // passphrase as well as the one of the file.
    InputField {
        id: keyPass
        objectName: "keyOwnPassphrase"
        visible: root.mode === "backup"
        echoMode: TextInput.Password
        passwordMaskDelay: 0
        inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
        placeholderText: App.tr("keys-form-key-pass", App.revision)
        Accessible.name: placeholderText
        Layout.fillWidth: true
        maximumLength: 1024
        onAccepted: pass.forceActiveFocus()
    }
    InputField {
        id: pass
        objectName: "keyPassphrase"
        visible: root.askPass
        echoMode: TextInput.Password
        passwordMaskDelay: 0
        inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
        placeholderText: App.tr(root.mode === "backup" ? "keys-form-backup-pass" : root.mode === "generate" ? "keys-form-new-pass" : "keys-form-pass", App.revision)
        Accessible.name: placeholderText
        Layout.fillWidth: true
        maximumLength: 1024
        onAccepted: root.askAgain ? again.forceActiveFocus() : root.submit()
    }
    Txt {
        visible: root.askAgain && pass.text !== ""
        text: App.tr("settings-io-pass-strength-" + App.passphraseStrength(pass.text), App.revision)
        color: root.passOk ? Theme.text : Theme.danger
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        Accessible.name: text
    }
    InputField {
        id: again
        objectName: "keyPassphraseAgain"
        visible: root.askAgain
        echoMode: TextInput.Password
        passwordMaskDelay: 0
        inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
        placeholderText: App.tr("settings-io-pass-again", App.revision)
        Accessible.name: placeholderText
        Layout.fillWidth: true
        invalid: text !== "" && text !== pass.text
        maximumLength: 1024
        onAccepted: root.submit()
    }
    ScrollView {
        visible: root.askText
        Layout.fillWidth: true
        Layout.preferredHeight: Theme.px(150)
        TextArea {
            id: paste
            wrapMode: TextEdit.WrapAnywhere
            selectByMouse: true
            font.family: "monospace"
            color: Theme.text
            background: Rectangle { color: Theme.card; border.color: Theme.outline; radius: Theme.radiusM }
            Accessible.name: App.tr("keys-form-" + root.mode + "-title", App.revision)
        }
    }
    RowLayout {
        visible: root.askFile
        Layout.fillWidth: true
        spacing: Theme.s2
        AppButton {
            text: App.tr(root.mode === "backup" ? "keys-form-file-save" : "keys-form-file-open", App.revision)
            onClicked: root.chooseFile()
        }
        Txt {
            text: root.filePath
            color: Theme.muted
            elide: Text.ElideMiddle
            wrapMode: Text.NoWrap
            Layout.fillWidth: true
            Accessible.name: text
        }
    }
    // A backup whose key needs more than 256 MiB of memory is restored only when allowed.
    CostWarning {
        id: cost
        mib: root.mode === "restore" && root.filePath !== "" ? Pgp.backupCost(root.filePath) : 0
    }
    RowLayout {
        Layout.fillWidth: true
        Item { Layout.fillWidth: true }
        AppButton {
            text: App.tr("dialog-cancel", App.revision)
            onClicked: root.close()
        }
        AppButton {
            id: ok
            kind: root.mode === "revoke" ? "danger" : "primary"
            text: App.tr("keys-form-" + root.mode + "-do", App.revision)
            enabled: root.ready
            onClicked: root.submit()
        }
    }
}
