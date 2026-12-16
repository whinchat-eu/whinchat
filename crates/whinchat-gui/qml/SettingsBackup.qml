import QtCore
import QtQuick
import QtQuick.Dialogs
import QtQuick.Layouts
import eu.whinchat.app

// Backup: export the settings to a file, import them from one (with a preview
// of what changes and an Apply/Cancel step), take the last import back.
SettingsPage {
    id: root
    readonly property var view: JSON.parse(App.backupJson || "{}")
    readonly property string state: view.state || "idle"

    title: App.tr("settings-page-backup", App.revision)

    // `file:///path` to `/path`.
    function localPath(url) {
        return decodeURIComponent(url.toString().replace(/^file:\/\//, ""))
    }
    function on(v) {
        if (v === "true") return App.tr("settings-io-on", App.revision)
        if (v === "false") return App.tr("settings-io-off", App.revision)
        return v === "" ? "—" : v
    }
    // One line of the preview.
    function describe(item) {
        if (item.group === "settings")
            return App.tr("settings-io-key-" + item.name, App.revision) + ": " + on(item.from) + " → " + on(item.to)
        if (item.group === "areas")
            return item.change === "changed" ? item.from + " → " + item.to : item.name
        const fields = item.fields.split(",").filter(f => f !== "")
            .map(f => App.tr("settings-io-field-" + f, App.revision)).join(", ")
        return fields === "" ? item.name : item.name + " (" + fields + ")"
    }
    function chooseExport() {
        saveDialog.createObject(root).open()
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
            currentFile: StandardPaths.writableLocation(StandardPaths.DocumentsLocation) + "/whinchat-settings.json"
            onAccepted: {
                App.exportSettings(root.localPath(selectedFile))
                destroy()
            }
            onRejected: destroy()
        }
    }
    Component {
        id: openDialog
        FileDialog {
            fileMode: FileDialog.OpenFile
            title: App.tr("settings-io-choose-import", App.revision)
            nameFilters: [App.tr("settings-io-filter", App.revision)]
            currentFolder: StandardPaths.writableLocation(StandardPaths.DocumentsLocation)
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
            Flow {
                spacing: Theme.s2
                Layout.fillWidth: true
                Layout.topMargin: Theme.s2
                AppButton {
                    objectName: "applyButton"
                    kind: "primary"
                    text: App.tr("settings-io-apply", App.revision)
                    onClicked: App.applyImport()
                }
                AppButton {
                    objectName: "cancelButton"
                    text: App.tr("settings-io-cancel", App.revision)
                    onClicked: App.cancelImport()
                }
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
