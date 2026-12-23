import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// Flat square button with an icon; `tip` is both tooltip and accessible name.
Button {
    id: root
    property string glyph
    property string tip
    property bool night: false
    property color iconColor: night ? Theme.sidebarText : Theme.text

    implicitWidth: Theme.control
    implicitHeight: Theme.control
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    Keys.onReturnPressed: if (enabled) clicked()
    Keys.onEnterPressed: if (enabled) clicked()
    Accessible.name: tip
    ToolTip.text: tip
    ToolTip.visible: (hovered || visualFocus) && tip !== ""
    ToolTip.delay: 600
    // A tip can hold another person's text (a file name). The tooltip is one item for all
    // controls, and its label reads markup (an `<img>` loads from its server): text only.
    Component.onCompleted: ToolTip.toolTip.contentItem.textFormat = Text.PlainText

    background: Rectangle {
        radius: Theme.radiusM
        color: root.down ? (root.night ? Theme.sidebarSelected : Theme.press)
             : root.hovered ? (root.night ? Theme.sidebarHover : Theme.hover) : "transparent"
        border.width: root.visualFocus ? 2 : 0
        border.color: root.night ? Theme.sidebarFocus : Theme.focus
    }
    contentItem: Item {
        Icon {
            anchors.centerIn: parent
            name: root.glyph
            color: root.iconColor
            opacity: root.enabled ? 1 : 0.4
        }
    }
}
