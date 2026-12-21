import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQuick.Dialogs
import eu.whinchat.app
import "RuleForm.js" as F

// Rules: "if a message is from this account, sender or conversation, or has this word, then
// mute, bookmark, move to an area, sort low, skip the notification, or never mute". They run
// on this computer, in the order of the list. `Rules.rulesJson` is described in
// docs/gui-contract.md and the whole feature in docs/scheduling-rules.md.
SettingsPage {
    id: root
    title: App.tr("settings-page-rules", App.revision)
    readonly property var rules: Util.parse(Rules.rulesJson)
    readonly property var status: Util.parseObject(Rules.statusJson)
    readonly property alias editor: ruleEditor
    readonly property alias deleteDialog: confirmDelete
    signal scheduledRequested

    function closePopups() {
        ruleEditor.close()
        confirmDelete.close()
    }
    // The line about the last action (saved, refused, imported ...); "" for nothing.
    function statusText(s) {
        if (!s)
            return ""
        if (s.ok === true) {
            const key = "rules-status-" + s.op
            return App.trArgs(key, JSON.stringify({ n: s.count === undefined ? 0 : s.count }), App.revision)
                + (s.warnings && s.warnings.length > 0 ? " " + App.trArgs("rules-status-warnings", JSON.stringify({ n: s.warnings.length }), App.revision) : "")
        }
        return App.trArgs("rules-error-" + s.error, JSON.stringify({ rule: s.rule === undefined ? 0 : s.rule }), App.revision)
    }

    Txt {
        text: App.tr("rules-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        objectName: "rejected"
        visible: Rules.rejected
        text: App.tr("rules-rejected", App.revision)
        color: Theme.warn
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
    }
    Txt {
        objectName: "status"
        visible: text !== ""
        text: root.statusText(root.status)
        color: root.status && root.status.ok === false ? Theme.danger : Theme.muted
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
    }
    Txt {
        objectName: "empty"
        visible: root.rules.length === 0
        text: App.tr("rules-none", App.revision)
        Layout.fillWidth: true
    }
    Repeater {
        model: root.rules
        delegate: Rectangle {
            id: card
            required property var modelData
            required property int index
            readonly property var rule: modelData
            readonly property var words: F.describe(rule, key => App.tr(key, App.revision))
            objectName: "rule-" + rule.id
            Layout.fillWidth: true
            implicitHeight: col.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
            opacity: rule.enabled ? 1 : 0.65
            ColumnLayout {
                id: col
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s2
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    Txt {
                        text: card.rule.name !== "" ? card.rule.name : App.trArgs("rules-unnamed", JSON.stringify({ n: card.index + 1 }), App.revision)
                        font.bold: true
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                    Switch {
                        id: enabled
                        objectName: "enabled"
                        checked: card.rule.enabled
                        Accessible.name: App.tr("rules-enabled", App.revision)
                        onToggled: {
                            const want = checked
                            checked = Qt.binding(() => card.rule.enabled)
                            Rules.setEnabled(card.rule.id, want)
                        }
                    }
                }
                Txt {
                    objectName: "if"
                    text: App.trArgs("rules-summary-if", JSON.stringify({ text: card.words.conditions }), App.revision)
                    Layout.fillWidth: true
                }
                Txt {
                    objectName: "then"
                    text: App.trArgs("rules-summary-then", JSON.stringify({ text: card.words.actions + (card.rule.stop ? " \u2022 " + App.tr("rules-stop", App.revision) : "") }), App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                Flow {
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    AppButton {
                        objectName: "edit"
                        text: App.tr("rules-edit", App.revision)
                        onClicked: ruleEditor.startEdit(card.rule)
                    }
                    AppButton {
                        objectName: "up"
                        enabled: card.index > 0
                        text: App.tr("rules-up", App.revision)
                        onClicked: Rules.moveRule(card.rule.id, true)
                    }
                    AppButton {
                        objectName: "down"
                        enabled: card.index < root.rules.length - 1
                        text: App.tr("rules-down", App.revision)
                        onClicked: Rules.moveRule(card.rule.id, false)
                    }
                    AppButton {
                        objectName: "delete"
                        glyph: "trash"
                        text: App.tr("rules-delete", App.revision)
                        onClicked: {
                            confirmDelete.ruleId = card.rule.id
                            confirmDelete.open()
                        }
                    }
                }
            }
        }
    }
    Flow {
        Layout.fillWidth: true
        spacing: Theme.s2
        AppButton {
            objectName: "addRule"
            kind: "primary"
            glyph: "plus"
            enabled: root.rules.length < 100
            text: App.tr("rules-add", App.revision)
            onClicked: ruleEditor.startNew()
        }
        AppButton {
            objectName: "import"
            text: App.tr("rules-import", App.revision)
            onClicked: importDialog.open()
        }
        AppButton {
            objectName: "export"
            enabled: root.rules.length > 0
            text: App.tr("rules-export", App.revision)
            onClicked: exportDialog.open()
        }
    }
    Txt {
        text: App.tr("rules-precedence", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        objectName: "routes"
        visible: Rules.routeCount > 0
        text: App.trArgs("rules-routes", JSON.stringify({ n: Rules.routeCount }), App.revision)
        Layout.fillWidth: true
    }
    AppButton {
        objectName: "clearRoutes"
        visible: Rules.routeCount > 0
        text: App.tr("rules-routes-clear", App.revision)
        onClicked: Rules.clearRoutes()
    }
    Rectangle {
        Layout.fillWidth: true
        implicitHeight: 1
        color: Theme.line
    }
    Txt {
        text: App.tr("sched-list-title", App.revision)
        font.bold: true
    }
    Txt {
        objectName: "scheduledSummary"
        text: App.trArgs("sched-settings-count", JSON.stringify({ n: Util.parse(Scheduler.itemsJson).length }), App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    AppButton {
        objectName: "showScheduled"
        glyph: "clock"
        text: App.tr("sched-show-list", App.revision)
        onClicked: root.scheduledRequested()
    }

    RuleEditor {
        id: ruleEditor
    }
    ConfirmDialog {
        id: confirmDelete
        property string ruleId: ""
        title: App.tr("rules-delete-title", App.revision)
        message: App.tr("rules-delete-message", App.revision)
        confirmText: App.tr("rules-delete", App.revision)
        danger: true
        onConfirmed: Rules.remove(ruleId)
    }
    FileDialog {
        id: importDialog
        fileMode: FileDialog.OpenFile
        nameFilters: ["JSON (*.json)"]
        title: App.tr("rules-import", App.revision)
        onAccepted: {
            importChoice.pending = String(selectedFile)
            importChoice.open()
        }
    }
    FileDialog {
        id: exportDialog
        fileMode: FileDialog.SaveFile
        defaultSuffix: "json"
        nameFilters: ["JSON (*.json)"]
        title: App.tr("rules-export", App.revision)
        onAccepted: Rules.exportTo(String(selectedFile))
    }
    // Import adds to the rules or replaces them: asked once the file is chosen.
    AppDialog {
        id: importChoice
        property string pending: ""
        title: App.tr("rules-import", App.revision)
        onClosed: pending = ""
        Txt {
            text: App.tr("rules-import-ask", App.revision)
            Layout.fillWidth: true
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.s2
            Item { Layout.fillWidth: true }
            AppButton {
                text: App.tr("dialog-cancel", App.revision)
                onClicked: importChoice.close()
            }
            AppButton {
                objectName: "importAdd"
                text: App.tr("rules-import-add", App.revision)
                onClicked: {
                    Rules.importFrom(importChoice.pending, false)
                    importChoice.close()
                }
            }
            AppButton {
                objectName: "importReplace"
                kind: "danger"
                text: App.tr("rules-import-replace", App.revision)
                onClicked: {
                    Rules.importFrom(importChoice.pending, true)
                    importChoice.close()
                }
            }
        }
    }
}
