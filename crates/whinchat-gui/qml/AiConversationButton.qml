import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The header button of a conversation for the local AI features (EXPERIMENTAL): the toggle for
// translating incoming messages of this conversation, and the summary. Only shown while a feature
// is on and the policy allows it. The summary dialog shows how many messages and characters go
// to which address BEFORE anything is sent; the answer is plain text and is forgotten on close.
Item {
    id: root
    objectName: "aiButton"
    property string accountId
    property string convId
    readonly property var view: Util.parseObject(Ai.stateJson) || ({})
    readonly property bool translationOn: Ai.allowed && (view.translation || {}).enabled === true
    readonly property bool summaryOn: Ai.allowed && (view.summary || {}).enabled === true
    readonly property string convKey: accountId + "|" + convId
    readonly property bool auto: ((view.translation || {}).auto || []).indexOf(convKey) >= 0
    readonly property var sum: Util.parseObject(Ai.summaryJson) || ({})
    readonly property alias summaryDialog: dialog
    property string range: "last50"

    visible: translationOn || summaryOn
    implicitWidth: visible ? Theme.control : 0
    implicitHeight: Theme.control

    function pick() {
        const r = range
        if (r.indexOf("last") === 0)
            Ai.prepareSummary(accountId, convId, "last", parseInt(r.substring(4)), 0)
        else
            Ai.prepareSummary(accountId, convId, "since", 0, Date.now() - parseInt(r.substring(5)) * 3600000)
    }

    IconButton {
        id: button
        anchors.fill: parent
        glyph: "notebook"
        tip: App.tr("ai-menu-title", App.revision)
        onClicked: menu.popup(button, 0, button.height)
    }
    AppMenu {
        id: menu
        background: Rectangle {
            implicitWidth: Theme.px(260)
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
        }
        MenuItem {
            objectName: "autoItem"
            visible: root.translationOn
            height: visible ? implicitHeight : 0
            checkable: true
            checked: root.auto
            text: App.tr("ai-translate-auto", App.revision)
            onTriggered: Ai.setAuto(root.accountId, root.convId, !root.auto)
        }
        MenuItem {
            objectName: "summarizeItem"
            visible: root.summaryOn
            height: visible ? implicitHeight : 0
            text: App.tr("ai-summary-menu", App.revision)
            onTriggered: {
                Ai.closeSummary()
                dialog.open()
            }
        }
    }

    AppDialog {
        id: dialog
        objectName: "summaryDialog"
        title: App.tr("ai-summary-title", App.revision)
        onClosed: Ai.closeSummary()
        Txt {
            text: App.tr("ai-experimental", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
        }
        ChoiceRow {
            visible: root.sum.stage === "idle" || root.sum.stage === "error"
            Layout.fillWidth: true
            title: App.tr("ai-summary-range", App.revision)
            current: root.range
            choices: ["last20", "last50", "last200", "since1", "since24", "since168"].map(v => ({ value: v, label: App.tr("ai-summary-range-" + v, App.revision) }))
            onPicked: v => root.range = v
        }
        Txt {
            objectName: "summaryError"
            visible: root.sum.stage === "error"
            text: App.tr("ai-summary-error-" + (root.sum.error || "failed"), App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        AppButton {
            objectName: "summaryPrepare"
            visible: root.sum.stage === "idle" || root.sum.stage === "error"
            text: App.tr("ai-summary-prepare", App.revision)
            onClicked: root.pick()
        }
        // What goes where, shown before the click.
        Txt {
            objectName: "summaryPlan"
            visible: root.sum.stage === "ready"
            text: root.sum.prepared ? App.trArgs("ai-summary-plan", JSON.stringify({ messages: root.sum.prepared.messages,
                chars: root.sum.prepared.chars, url: root.sum.prepared.url }), App.revision) : ""
            Layout.fillWidth: true
            wrapMode: Text.WrapAnywhere
        }
        Txt {
            visible: root.sum.stage === "ready" && root.sum.prepared && root.sum.prepared.truncated === true
            text: App.tr("ai-summary-truncated", App.revision)
            color: Theme.warn
            Layout.fillWidth: true
        }
        Txt {
            visible: root.sum.stage === "ready"
            text: App.tr("ai-summary-plan-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        RowLayout {
            visible: root.sum.stage === "ready"
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            AppButton {
                text: App.tr("dialog-cancel", App.revision)
                onClicked: Ai.cancelSummary()
            }
            AppButton {
                objectName: "summarySend"
                kind: "primary"
                text: App.tr("ai-summary-send", App.revision)
                onClicked: Ai.runSummary()
            }
        }
        Txt {
            visible: root.sum.stage === "running"
            text: App.tr("ai-summary-running", App.revision)
            Layout.fillWidth: true
        }
        AppButton {
            visible: root.sum.stage === "running"
            text: App.tr("dialog-cancel", App.revision)
            onClicked: Ai.cancelSummary()
        }
        TextEdit {
            objectName: "summaryText"
            visible: root.sum.stage === "done"
            text: String(root.sum.text || "")
            textFormat: TextEdit.PlainText
            readOnly: true
            selectByMouse: true
            wrapMode: TextEdit.Wrap
            color: Theme.text
            selectionColor: Theme.accent
            selectedTextColor: Theme.accentText
            font.family: Theme.fontFamily
            font.pixelSize: Theme.fontBody
            Layout.fillWidth: true
        }
        Txt {
            visible: root.sum.stage === "done"
            text: App.tr("ai-summary-untrusted", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        RowLayout {
            visible: root.sum.stage === "done"
            Layout.fillWidth: true
            CopyButton {
                objectName: "summaryCopy"
                value: String(root.sum.text || "")
                label: App.tr("ai-summary-copy", App.revision)
            }
            Item { Layout.fillWidth: true }
            AppButton {
                text: App.tr("ai-summary-close", App.revision)
                onClicked: dialog.close()
            }
        }
    }
}
