import QtQuick
import QtQuick.Dialogs
import QtQuick.Layouts
import eu.whinchat.app

// Backup: export the settings to a file (encrypted with a passphrase, or plain), import them from
// one (an encrypted file asks for its passphrase; the preview lists what changes, with a switch for
// each section, and an Apply/Cancel step), take the last import back.
SettingsPage {
    id: root
    readonly property var view: JSON.parse(App.backupJson || "{}")
    readonly property string state: view.state || "idle"

    title: App.tr("settings-page-backup", App.revision)

    // `file:///path` to `/path`.
    function localPath(url) {
        return decodeURIComponent(url.toString().replace(/^file:\/\//, ""))
    }
    readonly property alias exportDialog: exportPass
    readonly property alias importDialog: importPass
    readonly property bool exportedEncrypted: state === "exported-encrypted"
    readonly property var facts: view.facts || ({ sections: [], unknown: 0 })
    // "Encrypted file, version 1" and a hint when the file is from another version.
    function factsText() {
        const parts = []
        parts.push(App.tr(facts.encrypted ? "settings-io-facts-encrypted" : "settings-io-facts-plain", App.revision))
        if (facts.fileVersion !== undefined)
            parts.push(App.trArgs("settings-io-facts-version", JSON.stringify({ v: facts.fileVersion }), App.revision))
        return parts.join(" · ")
    }
    function on(v) {
        if (v === "true") return App.tr("settings-io-on", App.revision)
        if (v === "false") return App.tr("settings-io-off", App.revision)
        return v === "" ? "—" : v
    }
    // One line of the preview.
    function describe(item) {
        if (item.group === "settings") {
            const text = App.tr("settings-io-key-" + item.name, App.revision) + ": " + on(item.from) + " → " + on(item.to)
            return item.fields.split(",").indexOf("loosened") >= 0
                ? text + " (" + App.tr("settings-io-field-loosened", App.revision) + ")" : text
        }
        if (item.group === "areas")
            return item.change === "changed" ? item.from + " → " + item.to : item.name
        const fields = item.fields.split(",").filter(f => f !== "")
            .map(f => App.tr("settings-io-field-" + f, App.revision)).join(", ")
        return fields === "" ? item.name : item.name + " (" + fields + ")"
    }
    function chooseExport() {
        saveDialog.createObject(root).open()
    }
    // The file of an encrypted export is chosen first, then the passphrase is asked.
    property string encryptedTarget: ""
    function chooseExportEncrypted() {
        saveEncryptedDialog.createObject(root).open()
    }
    function chooseImport() {
        openDialog.createObject(root).open()
    }

    Component {
        id: saveDialog
        FileDialog {
            fileMode: FileDialog.SaveFile
            title: App.tr("settings-io-choose-export", App.revision)
            nameFilters: [App.tr("settings-io-filter", App.revision)]
            defaultSuffix: "json"
            onAccepted: {
                App.exportSettings(root.localPath(selectedFile))
                destroy()
            }
            onRejected: destroy()
        }
    }
    Component {
        id: saveEncryptedDialog
        FileDialog {
            fileMode: FileDialog.SaveFile
            title: App.tr("settings-io-choose-export", App.revision)
            nameFilters: [App.tr("settings-io-filter-age", App.revision)]
            defaultSuffix: "age"
            onAccepted: {
                root.encryptedTarget = root.localPath(selectedFile)
                exportPass.ask()
                destroy()
            }
            onRejected: destroy()
        }
    }
    BackupPassphraseDialog {
        id: exportPass
        objectName: "exportPass"
        confirm: true
        onPassphraseChosen: pass => {
            App.exportSettingsEncrypted(root.encryptedTarget, pass)
            root.encryptedTarget = ""
        }
    }
    BackupPassphraseDialog {
        id: importPass
        objectName: "importPass"
        fileName: root.view.file || ""
        errorKey: root.state === "passphrase" ? (root.view.error || "") : ""
        costMib: root.state === "passphrase" ? (root.view.costMib || 0) : 0
        onPassphraseChosen: (pass, agreed) => App.importPassphrase(pass, agreed)
        onClosed: {
            // Closing without a passphrase drops the file that waits.
            if (root.state === "passphrase" && !submitted)
                App.cancelImport()
        }
    }
    // An encrypted file asks for its passphrase; a wrong one asks again (every answer of the core
    // is a new view, `seq` makes two equal ones differ). `state` is not yet updated here.
    onViewChanged: if (view.state === "passphrase") importPass.ask()
    Component {
        id: openDialog
        FileDialog {
            fileMode: FileDialog.OpenFile
            title: App.tr("settings-io-choose-import", App.revision)
            nameFilters: [App.tr("settings-io-filter-all", App.revision)]
            onAccepted: {
                App.previewImport(root.localPath(selectedFile))
                destroy()
            }
            onRejected: destroy()
        }
    }

    Txt {
        text: App.tr("settings-io-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("settings-io-signin-note", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Flow {
        spacing: Theme.s2
        Layout.fillWidth: true
        AppButton {
            objectName: "exportEncryptedButton"
            kind: "primary"
            text: App.tr("settings-io-export-encrypted", App.revision)
            onClicked: root.chooseExportEncrypted()
        }
        AppButton {
            objectName: "exportButton"
            text: App.tr("settings-io-export", App.revision)
            onClicked: root.chooseExport()
        }
        AppButton {
            objectName: "importButton"
            text: App.tr("settings-io-import", App.revision)
            onClicked: root.chooseImport()
        }
    }

    Txt {
        objectName: "status"
        visible: text !== ""
        text: root.state === "exported" ? App.trArgs("settings-io-exported", JSON.stringify({ file: root.view.file }), App.revision)
            : root.exportedEncrypted ? App.trArgs("settings-io-exported-encrypted", JSON.stringify({ file: root.view.file }), App.revision)
            : root.state === "applied" ? App.tr("settings-io-applied", App.revision)
            : root.state === "undone" ? App.tr("settings-io-undone", App.revision)
            : root.state === "failed" ? App.tr("settings-io-error-" + root.view.error, App.revision) : ""
        color: root.state === "failed" ? Theme.danger : Theme.text
        Layout.fillWidth: true
        Accessible.role: Accessible.StaticText
    }

    // The preview: what would change, and the step that applies it.
    Rectangle {
        objectName: "preview"
        visible: root.state === "preview"
        Layout.fillWidth: true
        implicitHeight: previewCol.implicitHeight + 2 * Theme.s3
        radius: Theme.radiusM
        color: Theme.card
        border.color: Theme.line

        ColumnLayout {
            id: previewCol
            anchors.fill: parent
            anchors.margins: Theme.s3
            spacing: Theme.s2
            Txt {
                text: App.trArgs("settings-io-preview-title", JSON.stringify({ file: root.view.file || "" }), App.revision)
                font.bold: true
                Layout.fillWidth: true
                Accessible.role: Accessible.Heading
            }
            Txt {
                text: App.tr("settings-io-preview-hint", App.revision)
                color: Theme.muted
                Layout.fillWidth: true
            }
            Txt {
                objectName: "facts"
                text: root.factsText()
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
            }
            Txt {
                objectName: "unknown"
                visible: root.facts.unknown > 0
                text: App.trArgs("settings-io-unknown", JSON.stringify({ n: root.facts.unknown, names: (root.facts.unknownNames || []).join(", ") }), App.revision)
                color: Theme.warn
                Layout.fillWidth: true
                Accessible.role: Accessible.StaticText
            }
            Txt {
                text: App.tr("settings-io-sections", App.revision)
                font.bold: true
                Layout.fillWidth: true
                Layout.topMargin: Theme.s1
            }
            Repeater {
                model: root.facts.sections || []
                delegate: SwitchRow {
                    required property var modelData
                    objectName: "section-" + modelData.name
                    label: App.tr("settings-io-group-" + modelData.name, App.revision)
                        + " (" + App.trArgs("settings-io-section-changes", JSON.stringify({ n: modelData.changes }), App.revision) + ")"
                    value: modelData.on
                    enabled: modelData.changes > 0
                    onToggledTo: on => App.setImportSection(modelData.name, on)
                    Layout.fillWidth: true
                }
            }
            Flow {
                spacing: Theme.s2
                Layout.fillWidth: true
                Layout.topMargin: Theme.s1
                AppButton {
                    objectName: "applyButton"
                    kind: "primary"
                    enabled: (root.facts.sections || []).some(x => x.on)
                    text: App.tr("settings-io-apply", App.revision)
                    onClicked: App.applyImport()
                }
                AppButton {
                    objectName: "cancelButton"
                    text: App.tr("settings-io-cancel", App.revision)
                    onClicked: App.cancelImport()
                }
            }
            Txt {
                visible: (root.view.items || []).length === 0
                text: App.tr("settings-io-nothing", App.revision)
                Layout.fillWidth: true
            }
            Txt {
                visible: (root.view.items || []).length > 0
                text: App.trArgs("settings-io-count-added", JSON.stringify({ n: root.view.counts ? root.view.counts.added : 0 }), App.revision)
                    + " · " + App.trArgs("settings-io-count-changed", JSON.stringify({ n: root.view.counts ? root.view.counts.changed : 0 }), App.revision)
                    + " · " + App.trArgs("settings-io-count-removed", JSON.stringify({ n: root.view.counts ? root.view.counts.removed : 0 }), App.revision)
                font.bold: true
                Layout.fillWidth: true
            }
            Repeater {
                model: root.view.items || []
                delegate: RowLayout {
                    id: line
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    Accessible.role: Accessible.ListItem
                    Accessible.name: App.tr("settings-io-change-" + modelData.change, App.revision)
                        + ", " + App.tr("settings-io-group-" + modelData.group, App.revision) + ", " + root.describe(modelData)
                    Rectangle {
                        radius: Theme.radiusS
                        color: line.modelData.change === "added" ? Theme.success
                            : line.modelData.change === "removed" ? Theme.danger : Theme.warn
                        implicitWidth: tag.implicitWidth + Theme.s2 * 2
                        implicitHeight: tag.implicitHeight + 4
                        Layout.alignment: Qt.AlignTop
                        Txt {
                            id: tag
                            anchors.centerIn: parent
                            text: App.tr("settings-io-change-" + line.modelData.change, App.revision)
                            color: Theme.accentText
                            font.pixelSize: Theme.fontSmall
                            font.bold: true
                        }
                    }
                    Txt {
                        text: App.tr("settings-io-group-" + line.modelData.group, App.revision) + ": " + root.describe(line.modelData)
                        Layout.fillWidth: true
                    }
                }
            }
            Txt {
                visible: (root.view.policyRefused || 0) > 0
                text: App.trArgs("settings-io-policy-refused", JSON.stringify({ n: root.view.policyRefused || 0 }), App.revision)
                color: Theme.warn
                Layout.fillWidth: true
            }
        }
    }

    Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.line; visible: root.view.canUndo === true }
    ColumnLayout {
        visible: root.view.canUndo === true
        spacing: Theme.s2
        Layout.fillWidth: true
        Txt {
            text: App.tr("settings-io-undo-hint", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        AppButton {
            objectName: "undoButton"
            text: App.tr("settings-io-undo", App.revision)
            onClicked: App.undoImport()
        }
    }
}
