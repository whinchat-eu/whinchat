import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Dialogs
import QtQuick.Layouts
import eu.whinchat.app

// Text snippets: named texts with the placeholders {date}, {time}, {name} (the conversation) and
// {me} (the account), filled in on this computer when one is inserted (type / in an empty message,
// then the abbreviation or a part of the name; the button beside the message field; or Ctrl+K). They are kept in the encrypted local file. The
// export is a plain JSON file the person chooses where to write; an import adds, it never overwrites.
Item {
    id: root
    readonly property var snippets: Util.parse(Quick.snippetsJson)
    readonly property var result: Util.parseObject(Quick.resultJson)
    // The snippet that is edited ("" for a new one) and whether the form is open.
    property string editId: ""
    property bool editing: false
    // "", "name", "text", "duplicate", "full": what the last save was refused for.
    readonly property alias nameInput: nameField
    readonly property alias abbrInput: abbrField
    readonly property alias textInput: textField
    readonly property alias saveButton: saveButton
    readonly property alias list: view
    function closePopups() {
        importDialog.close()
        exportDialog.close()
    }
    function startNew() {
        editId = ""
        nameField.text = ""
        abbrField.text = ""
        textField.text = ""
        editing = true
        nameField.forceActiveFocus()
    }
    function startEdit(s) {
        editId = s.id
        nameField.text = s.name
        abbrField.text = s.abbr || ""
        textField.text = s.text
        editing = true
        nameField.forceActiveFocus()
    }
    function save() {
        Quick.snippetSave(editId, nameField.text, abbrField.text, textField.text)
    }
    // The form closes when the core took the snippet; a refusal stays visible below it.
    Connections {
        target: Quick
        function onRevisionChanged() {
            if (root.editing && root.saved(nameField.text, abbrField.text, textField.text))
                root.editing = false
        }
    }
    // (the core keeps the abbreviation trimmed and without a leading "/")
    function saved(name, abbr, text) {
        const a = abbr.trim().replace(/^\/+/, "")
        return root.snippets.some(s => s.name === name.trim() && (s.abbr || "") === a && s.text === text)
    }

    FileDialog {
        id: importDialog
        fileMode: FileDialog.OpenFile
        title: App.tr("snippets-import-title", App.revision)
        nameFilters: ["JSON (*.json)"]
        onAccepted: Quick.snippetImport(String(selectedFile))
    }
    FileDialog {
        id: exportDialog
        fileMode: FileDialog.SaveFile
        title: App.tr("snippets-export-title", App.revision)
        nameFilters: ["JSON (*.json)"]
        defaultSuffix: "json"
        onAccepted: Quick.snippetExport(String(selectedFile))
    }

    SettingsPage {
        anchors.fill: parent
        title: App.tr("settings-page-snippets", App.revision)

        Txt {
            text: App.tr("snippets-intro", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Txt {
            text: App.tr("snippets-placeholders", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Txt {
            visible: Quick.status === "memory" || Quick.status === "unreadable" || Quick.status === "rolled-back"
            text: App.tr("quick-status-" + Quick.status, App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        // A Flow, not a row: in a narrow pane the buttons wrap instead of widening the page.
        Flow {
            Layout.fillWidth: true
            spacing: Theme.s2
            AppButton {
                text: App.tr("snippets-add", App.revision)
                glyph: "plus"
                kind: "primary"
                onClicked: root.startNew()
            }
            AppButton {
                text: App.tr("snippets-import", App.revision)
                onClicked: importDialog.open()
            }
            AppButton {
                text: App.tr("snippets-export", App.revision)
                enabled: root.snippets.length > 0
                onClicked: exportDialog.open()
            }
        }
        Txt {
            visible: root.result !== null && root.result.kind === "snippet-import"
            text: root.result && root.result.kind === "snippet-import"
                ? App.trArgs("snippets-import-done", JSON.stringify({ added: root.result.added, skipped: root.result.skipped, invalid: root.result.invalid }), App.revision) : ""
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        Txt {
            visible: root.result !== null && root.result.kind === "snippet-export"
            text: root.result && root.result.kind === "snippet-export"
                ? App.trArgs("snippets-export-done", JSON.stringify({ n: root.result.count }), App.revision) : ""
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        Txt {
            visible: root.result !== null && root.result.kind === "error"
            text: root.result && root.result.kind === "error" ? App.tr(root.result.key, App.revision) : ""
            color: Theme.danger
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        Rectangle {
            visible: root.editing
            Layout.fillWidth: true
            implicitHeight: form.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
            ColumnLayout {
                id: form
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s2
                Txt {
                    text: App.tr("snippets-name", App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                }
                InputField {
                    id: nameField
                    Layout.fillWidth: true
                    maximumLength: 64
                    Accessible.name: App.tr("snippets-name", App.revision)
                }
                Txt {
                    text: App.tr("snippets-abbr", App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                }
                InputField {
                    id: abbrField
                    Layout.fillWidth: true
                    maximumLength: 16
                    Accessible.name: App.tr("snippets-abbr", App.revision)
                    Accessible.description: App.tr("snippets-abbr-hint", App.revision)
                }
                Txt {
                    text: App.tr("snippets-abbr-hint", App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                Txt {
                    text: App.tr("snippets-text", App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                }
                ScrollView {
                    Layout.fillWidth: true
                    Layout.preferredHeight: Theme.px(110)
                    TextArea {
                        id: textField
                        wrapMode: TextEdit.Wrap
                        selectByMouse: true
                        font.family: Theme.fontFamily
                        font.pixelSize: Theme.fontBody
                        color: Theme.text
                        Accessible.name: App.tr("snippets-text", App.revision)
                        // Tab and Shift+Tab leave the text (a tab character is no use in a message).
                        KeyNavigation.priority: KeyNavigation.BeforeItem
                        KeyNavigation.tab: saveButton.enabled ? saveButton : cancelButton
                        KeyNavigation.backtab: abbrField
                        background: Rectangle {
                            radius: Theme.radiusM
                            color: Theme.card
                            border.width: textField.activeFocus ? 2 : 1
                            border.color: textField.activeFocus ? Theme.focus : Theme.outline
                        }
                    }
                }
                RowLayout {
                    spacing: Theme.s2
                    AppButton {
                        id: saveButton
                        text: App.tr("snippets-save", App.revision)
                        kind: "primary"
                        enabled: nameField.text.trim() !== "" && textField.text.trim() !== ""
                        onClicked: root.save()
                    }
                    AppButton {
                        id: cancelButton
                        text: App.tr("snippets-cancel", App.revision)
                        onClicked: {
                            root.editing = false
                            Quick.dismissResult()
                        }
                    }
                }
            }
        }
        Txt {
            visible: root.snippets.length === 0 && !root.editing
            text: App.tr("snippets-empty", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        ListView {
            id: view
            visible: root.snippets.length > 0
            Layout.fillWidth: true
            Layout.preferredHeight: contentHeight
            interactive: false
            spacing: Theme.s2
            model: root.snippets
            Accessible.role: Accessible.List
            Accessible.name: App.tr("settings-page-snippets", App.revision)
            delegate: Rectangle {
                id: row
                required property var modelData
                width: ListView.view.width
                height: rowCol.implicitHeight + 2 * Theme.s3
                radius: Theme.radiusM
                color: Theme.card
                border.color: Theme.line
                Accessible.role: Accessible.ListItem
                Accessible.name: modelData.abbr ? modelData.name + ", /" + modelData.abbr : modelData.name
                ColumnLayout {
                    id: rowCol
                    anchors.fill: parent
                    anchors.margins: Theme.s3
                    spacing: Theme.s1
                    RowLayout {
                        spacing: Theme.s2
                        Layout.fillWidth: true
                        Txt {
                            text: row.modelData.name
                            font.bold: true
                            Layout.fillWidth: true
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                        }
                        Txt {
                            visible: !!row.modelData.abbr
                            text: "/" + (row.modelData.abbr || "")
                            color: Theme.muted
                            wrapMode: Text.NoWrap
                        }
                    }
                    Txt {
                        text: row.modelData.text
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        maximumLineCount: 2
                        elide: Text.ElideRight
                        Layout.fillWidth: true
                    }
                    RowLayout {
                        spacing: Theme.s2
                        AppButton {
                            text: App.tr("snippets-edit", App.revision)
                            glyph: "pencil-simple"
                            onClicked: root.startEdit(row.modelData)
                        }
                        AppButton {
                            text: App.tr("snippets-remove", App.revision)
                            glyph: "trash"
                            onClicked: Quick.snippetRemove(row.modelData.id)
                        }
                    }
                }
            }
        }
    }
}
