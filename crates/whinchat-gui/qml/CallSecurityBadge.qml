import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// The honest protection of a call, in the visual language of the conversation lock: a padlock
// and a word. `none` is the red unprotected lock, `transport` the "encrypted" one (encrypted up
// to the server, not end-to-end), `e2e` the green end-to-end one, shown only when it was negotiated.
Item {
    id: root
    property string security: "none"
    property bool showLabel: true
    // The label wraps inside the width a layout gives (narrow windows); else it is one line.
    property bool wrap: false
    readonly property string level: security === "e2e" ? "e2e" : security === "transport" ? "encrypted" : "unprotected"
    readonly property string label: App.tr("call-security-" + security, App.revision)
    readonly property string hint: App.tr("call-security-" + security + "-hint", App.revision)

    implicitWidth: wrap ? Theme.iconSize + Theme.s2 + labelText.implicitWidth : row.implicitWidth
    implicitHeight: Math.max(Theme.iconSize, row.implicitHeight)
    Accessible.role: Accessible.StaticText
    Accessible.name: label
    Accessible.description: hint

    Row {
        id: row
        spacing: Theme.s2
        anchors.verticalCenter: parent.verticalCenter
        Icon {
            name: Theme.levelIcon(root.level)
            color: Theme.levelColor(root.level, false)
            anchors.verticalCenter: parent.verticalCenter
        }
        Txt {
            id: labelText
            visible: root.showLabel
            width: root.wrap ? Math.max(0, root.width - Theme.iconSize - Theme.s2) : implicitWidth
            text: root.label
            color: Theme.levelColor(root.level, false)
            font.bold: true
            font.pixelSize: Theme.fontSmall
            wrapMode: root.wrap ? Text.Wrap : Text.NoWrap
            anchors.verticalCenter: parent.verticalCenter
        }
    }
    HoverHandler { id: hover }
    ToolTip.text: root.label + "\n" + root.hint
    ToolTip.visible: hover.hovered
    ToolTip.delay: 500
}
