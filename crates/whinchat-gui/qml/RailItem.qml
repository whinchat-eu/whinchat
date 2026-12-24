import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// One entry of the area rail: a tile (icon or initials), an unread badge and the name.
Button {
    id: root
    property string glyph
    property string label
    property int unread: 0
    property bool selected: false
    property bool compact: false
    signal contextRequested

    implicitHeight: Theme.px(compact ? 52 : 74)
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    Keys.onReturnPressed: if (enabled) clicked()
    Keys.onEnterPressed: if (enabled) clicked()
    Accessible.role: Accessible.RadioButton
    Accessible.checked: selected
    Accessible.name: label + (unread > 0 ? ", " + App.trArgs("unread-count", JSON.stringify({ n: unread }), App.revision) : "")
    ToolTip.text: label
    ToolTip.visible: compact && (hovered || visualFocus)
    ToolTip.delay: 500
    Keys.onMenuPressed: contextRequested()
    Keys.onPressed: event => {
        if (event.key === Qt.Key_F10 && (event.modifiers & Qt.ShiftModifier)) {
            contextRequested()
            event.accepted = true
        }
    }

    TapHandler {
        acceptedButtons: Qt.RightButton
        onTapped: root.contextRequested()
    }
    TapHandler {
        onLongPressed: root.contextRequested()
    }

    background: Rectangle {
        radius: Theme.radiusM
        color: root.selected ? Theme.sidebarSelected : root.hovered ? Theme.sidebarHover : "transparent"
        border.width: root.visualFocus ? 2 : 0
        border.color: Theme.sidebarFocus
        Rectangle {
            visible: root.selected
            width: 3
            height: parent.height - 2 * Theme.s3
            radius: 2
            color: Theme.accent
            anchors.verticalCenter: parent.verticalCenter
        }
    }
    contentItem: Column {
        spacing: 2
        Item {
            id: tile
            width: Theme.px(40)
            height: Theme.px(40)
            anchors.horizontalCenter: parent.horizontalCenter
            Rectangle {
                anchors.fill: parent
                radius: Theme.radiusM
                color: root.selected ? Theme.accent : Theme.sidebarField
                border.width: 1
                border.color: root.selected ? Theme.accent : Theme.sidebarOutline
            }
            Icon {
                visible: root.glyph !== ""
                anchors.centerIn: parent
                name: root.glyph
                color: root.selected ? Theme.accentText : Theme.sidebarText
            }
            Txt {
                visible: root.glyph === ""
                anchors.centerIn: parent
                text: Util.initials(root.label)
                color: root.selected ? Theme.accentText : Theme.sidebarText
                font.bold: true
                wrapMode: Text.NoWrap
            }
            Rectangle {
                visible: root.unread > 0
                x: parent.width - width + 6
                y: -6
                height: Theme.px(18)
                width: Math.max(18, badge.implicitWidth + Theme.s2)
                radius: height / 2
                color: Theme.accent
                border.width: 2
                border.color: Theme.rail
                Txt {
                    id: badge
                    anchors.centerIn: parent
                    text: root.unread > 99 ? "99+" : String(root.unread)
                    color: Theme.accentText
                    font.bold: true
                    font.pixelSize: Theme.px(11)
                    wrapMode: Text.NoWrap
                }
            }
        }
        Txt {
            visible: !root.compact
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            text: root.label
            color: Theme.sidebarText
            font.pixelSize: Theme.fontSmall
            elide: Text.ElideRight
            wrapMode: Text.NoWrap
        }
    }
}
