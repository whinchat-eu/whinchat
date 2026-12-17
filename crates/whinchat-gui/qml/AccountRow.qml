import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// One account in a list: colour, label, backend name, state, protection level.
// Clicking the row emits `activated`; the level icon opens the security details.
Button {
    id: root
    // The row object of AccountsModel; `state` is also an Item property, so no role properties here.
    required property var model
    readonly property string accountId: model.accountId
    readonly property string label: model.label
    readonly property string accState: model.state
    readonly property string level: model.level
    property bool showLevel: true
    signal activated
    signal securityRequested

    readonly property string kind: model.kind
    // The account's helper process is not running (only when backends run in their own processes).
    readonly property bool procIssue: model.processState !== "" && model.processState !== "running"
    readonly property string stateText: App.tr("account-state-" + accState, App.revision)
    readonly property string kindText: App.tr(kind === "work" ? "account-kind-work" : "account-kind-personal", App.revision)

    implicitHeight: Theme.px(64)
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    Keys.onReturnPressed: if (enabled) clicked()
    Keys.onEnterPressed: if (enabled) clicked()
    Accessible.name: label + ", " + model.name + ", " + kindText + ", " + stateText
        + (procIssue ? ", " + model.processText : "")
    ToolTip.text: model.processTip
    ToolTip.visible: hovered && model.processTip !== ""
    ToolTip.delay: 600
    onClicked: activated()

    background: Rectangle {
        radius: Theme.radiusM
        color: root.down ? Theme.press : root.hovered ? Theme.hover : Theme.card
        border.width: root.visualFocus ? 3 : 1
        border.color: root.visualFocus ? Theme.focus : Theme.line
    }
    contentItem: RowLayout {
        spacing: Theme.s3
        AccountDot {
            accountColor: root.model.color
            abbr: root.model.abbr
            label: root.label
            size: Theme.px(36)
            showAbbr: true
            Layout.leftMargin: Theme.s2
        }
        ColumnLayout {
            spacing: 0
            Layout.fillWidth: true
            Txt {
                text: root.label
                font.bold: true
                elide: Text.ElideRight
                wrapMode: Text.NoWrap
                Layout.fillWidth: true
            }
            Txt {
                text: root.procIssue ? root.model.processText
                    : root.model.name + " · " + root.kindText + " · " + root.stateText
                color: root.accState === "blocked" || root.model.processState === "failed" ? Theme.danger
                    : root.procIssue ? Theme.warn : Theme.muted
                font.pixelSize: Theme.fontSmall
                elide: Text.ElideRight
                wrapMode: Text.NoWrap
                Layout.fillWidth: true
            }
        }
        Icon {
            visible: root.procIssue
            name: root.model.processState === "failed" ? "warning-circle" : "arrow-clockwise"
            color: root.model.processState === "failed" ? Theme.danger : Theme.warn
            size: Theme.px(18)
            Accessible.ignored: true
        }
        SecurityIcon {
            visible: root.showLevel
            level: root.level
            onClicked: root.securityRequested()
        }
        Icon {
            name: "caret-left"
            rotation: 180
            color: Theme.muted
            Layout.rightMargin: Theme.s2
        }
    }
}
