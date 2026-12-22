import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// A problem in plain words (the one shared component for them): what the person was doing,
// what went wrong, what to do next, and the technical line folded away under "Details".
// The details never hold a secret or message text: the core builds them from fixed words, and
// callers pass nothing else (docs/gui-contract.md, errorInfo).
Rectangle {
    id: root
    // What the person was doing ("Your message was not sent."), optional.
    property string title: ""
    // What went wrong.
    property string message: ""
    // What to do next, optional.
    property string next: ""
    // The technical line, optional; without it there is no "Details" button.
    property string detail: ""
    // "danger" (red) or "warn" (amber).
    property string tone: "danger"
    property bool dismissible: true
    // A button for the next step, optional ("Open the accounts").
    property string actionText: ""
    property bool expanded: false
    signal dismissed
    signal actionTriggered

    readonly property color ink: tone === "warn" ? Theme.warn : Theme.danger
    readonly property bool hasDetail: detail !== ""

    color: tone === "warn" ? Theme.warnBg : Theme.dangerBg
    implicitHeight: row.implicitHeight + 2 * Theme.s2
    Accessible.role: Accessible.AlertMessage
    Accessible.name: [title, message, next].filter(t => t !== "").join(" ")
    Accessible.description: expanded ? detail : ""

    RowLayout {
        id: row
        anchors.fill: parent
        anchors.leftMargin: Theme.s3
        anchors.rightMargin: Theme.s1
        anchors.topMargin: Theme.s2
        anchors.bottomMargin: Theme.s2
        spacing: Theme.s3
        Icon {
            name: root.tone === "warn" ? "wifi-slash" : "warning-circle"
            color: root.ink
            Layout.alignment: Qt.AlignTop
            Layout.topMargin: Theme.s2
        }
        ColumnLayout {
            Layout.fillWidth: true
            Layout.alignment: Qt.AlignVCenter
            spacing: Theme.s1
            Txt {
                objectName: "problemTitle"
                visible: root.title !== ""
                text: root.title
                color: root.ink
                font.bold: true
                Layout.fillWidth: true
            }
            Txt {
                objectName: "problemMessage"
                text: root.message
                color: root.ink
                font.bold: root.title === ""
                Layout.fillWidth: true
            }
            Txt {
                objectName: "problemNext"
                visible: root.next !== ""
                text: root.next
                color: Theme.text
                Layout.fillWidth: true
            }
            RowLayout {
                spacing: Theme.s2
                visible: root.actionText !== "" || root.hasDetail
                AppButton {
                    objectName: "problemAction"
                    visible: root.actionText !== ""
                    kind: "secondary"
                    text: root.actionText
                    onClicked: root.actionTriggered()
                }
                AppButton {
                    objectName: "problemDetailsButton"
                    visible: root.hasDetail
                    kind: "ghost"
                    glyph: root.expanded ? "caret-down" : "caret-right"
                    text: App.tr(root.expanded ? "problem-details-hide" : "problem-details", App.revision)
                    Accessible.description: App.tr("problem-details-hint", App.revision)
                    onClicked: root.expanded = !root.expanded
                }
            }
            Txt {
                objectName: "problemDetail"
                visible: root.expanded && root.hasDetail
                text: root.detail
                color: Theme.muted
                font.family: "monospace"
                font.pixelSize: Theme.fontSmall
                wrapMode: Text.WrapAnywhere
                Layout.fillWidth: true
            }
        }
        IconButton {
            objectName: "problemDismiss"
            visible: root.dismissible
            glyph: "x"
            tip: App.tr("dismiss", App.revision)
            iconColor: root.ink
            Layout.alignment: Qt.AlignTop
            onClicked: root.dismissed()
        }
    }
}
