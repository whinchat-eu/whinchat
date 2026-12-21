import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// Protection level of a connection as a padlock icon (never a shield: shields are
// reserved for verification). The shape differs per level, colour is a second cue.
// Tooltip (hover and keyboard focus) shows label and one sentence; with
// `interactive` the icon is a button that opens the details.
Button {
    id: root
    property string level: "unknown"
    property int size: Theme.iconSize
    property bool night: false
    property bool showLabel: false
    property bool interactive: true
    readonly property string label: App.tr("level-" + level, App.revision)
    readonly property string hint: App.tr("level-" + level + "-hint", App.revision)
    readonly property color tint: Theme.levelColor(level, night)

    implicitWidth: row.implicitWidth + (interactive ? 2 * Theme.s2 : 0)
    implicitHeight: interactive ? Theme.control : size
    hoverEnabled: true
    focusPolicy: interactive ? Qt.StrongFocus : Qt.NoFocus
    Keys.onReturnPressed: if (interactive) clicked()
    Keys.onEnterPressed: if (interactive) clicked()
    Accessible.role: interactive ? Accessible.Button : Accessible.StaticText
    Accessible.name: label
    Accessible.description: hint
    ToolTip.text: label + "\n" + hint
    ToolTip.visible: (hovered || visualFocus) && label !== ""
    ToolTip.delay: 500

    background: Rectangle {
        radius: Theme.radiusM
        visible: root.interactive
        color: root.down ? (root.night ? Theme.sidebarSelected : Theme.press)
             : root.hovered ? (root.night ? Theme.sidebarHover : Theme.hover) : "transparent"
        border.width: root.visualFocus ? 2 : 0
        border.color: root.night ? Theme.sidebarFocus : Theme.focus
    }
    contentItem: Item {
        implicitWidth: row.implicitWidth
        implicitHeight: row.implicitHeight
        Row {
            id: row
            anchors.centerIn: parent
            spacing: Theme.s2
            Icon {
                name: Theme.levelIcon(root.level)
                size: root.size
                color: root.tint
                anchors.verticalCenter: parent.verticalCenter
            }
            Txt {
                visible: root.showLabel
                text: root.label
                color: root.tint
                font.bold: true
                font.pixelSize: Theme.fontSmall
                wrapMode: Text.NoWrap
                anchors.verticalCenter: parent.verticalCenter
            }
        }
    }
}
