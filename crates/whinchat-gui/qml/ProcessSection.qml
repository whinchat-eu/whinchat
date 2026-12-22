import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The helper process of an account (each account runs in its own process): its state in
// plain words, the sandbox the host reported, and a button to start it again after it
// stopped for good. Hidden when the backend runs inside the app.
ColumnLayout {
    id: root
    required property var model
    readonly property string procState: model.processState
    readonly property bool problem: procState !== "" && procState !== "running"

    visible: procState !== ""
    spacing: Theme.s2

    Txt { text: App.tr("process-title", App.revision); font.bold: true; Layout.fillWidth: true }
    RowLayout {
        spacing: Theme.s3
        Layout.fillWidth: true
        Icon {
            name: root.procState === "failed" ? "warning-circle" : root.problem ? "arrow-clockwise" : "check-circle-fill"
            color: root.procState === "failed" ? Theme.danger : root.problem ? Theme.warn : Theme.success
            size: Theme.px(18)
        }
        Txt {
            text: App.tr("process-state-" + root.procState, App.revision)
            font.bold: true
            color: root.procState === "failed" ? Theme.danger : root.problem ? Theme.warn : Theme.text
            Layout.fillWidth: true
            ToolTip.text: root.model.processTip
            ToolTip.visible: tipArea.containsMouse && root.model.processTip !== ""
            ToolTip.delay: 400
            MouseArea {
                id: tipArea
                anchors.fill: parent
                hoverEnabled: true
                acceptedButtons: Qt.NoButton
            }
        }
    }
    ProblemNotice {
        objectName: "processProblem"
        visible: root.problem
        tone: root.procState === "failed" ? "danger" : "warn"
        dismissible: false
        message: root.model.processText
        next: App.tr("process-next-" + root.procState, App.revision)
        detail: "process=" + root.procState + "; restarts=" + root.model.processRestarts
        Layout.fillWidth: true
    }
    Txt {
        text: App.trArgs("process-restarts", JSON.stringify({ count: root.model.processRestarts }), App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        text: root.model.sandboxSummary !== ""
            ? root.model.sandboxSummary
            : App.tr("process-sandbox-unknown", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    AppButton {
        visible: root.procState === "failed" || root.procState === "stopped"
        glyph: "arrow-clockwise"
        text: App.tr("process-restart", App.revision)
        Accessible.name: App.trArgs("process-restart-named", JSON.stringify({ name: root.model.label }), App.revision)
        onClicked: App.restartProcess(root.model.accountId)
    }
    Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.line }
}
