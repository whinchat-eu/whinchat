import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// Shows the own presence and lets the user pick another one (or "auto").
Button {
    id: root
    property bool night: false
    readonly property var choices: ["available", "busy", "dnd", "away", "brb", "offline", "auto"]
    readonly property color fg: night ? Theme.sidebarText : Theme.text

    function label(name) {
        return App.tr(name === "auto" ? "presence-auto" : "presence-" + name, App.revision)
    }

    implicitHeight: Theme.control
    implicitWidth: row.implicitWidth + 2 * Theme.s3
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    Accessible.name: App.tr("presence-menu-tip", App.revision) + ": " + label(App.presence)
    ToolTip.text: App.tr("presence-menu-tip", App.revision)
    ToolTip.visible: hovered
    ToolTip.delay: 600
    function openMenu() {
        menu.popup(0, height + Theme.s1)
    }
    function closeMenu() {
        menu.close()
    }

    onClicked: openMenu()

    background: Rectangle {
        radius: Theme.radiusM
        color: root.down ? (root.night ? Theme.sidebarSelected : Theme.press)
            : root.hovered ? (root.night ? Theme.sidebarHover : Theme.hover) : "transparent"
        border.width: root.visualFocus ? 2 : 0
        border.color: root.night ? Theme.sidebarFocus : Theme.focus
    }
    contentItem: Row {
        id: row
        spacing: Theme.s2
        PresenceDot {
            presence: App.presence
            size: 16
            ringColor: "transparent"
            night: root.night
            anchors.verticalCenter: parent.verticalCenter
        }
        Txt {
            text: root.label(App.presence)
            color: root.fg
            wrapMode: Text.NoWrap
            anchors.verticalCenter: parent.verticalCenter
        }
        Icon {
            name: "caret-down"
            size: 14
            color: root.night ? Theme.sidebarMuted : Theme.muted
            anchors.verticalCenter: parent.verticalCenter
        }
    }

    Menu {
        id: menu
        width: 220
        background: Rectangle {
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
        }
        Repeater {
            model: root.choices
            MenuItem {
                id: item
                required property string modelData
                implicitHeight: Theme.control
                onTriggered: App.setPresence(modelData)
                Accessible.name: root.label(modelData)
                contentItem: Row {
                    spacing: Theme.s3
                    leftPadding: Theme.s3
                    PresenceDot {
                        visible: item.modelData !== "auto"
                        presence: item.modelData
                        size: 20
                        ringColor: "transparent"
                        anchors.verticalCenter: parent.verticalCenter
                    }
                    Icon {
                        visible: item.modelData === "auto"
                        name: "arrow-clockwise"
                        size: 20
                        anchors.verticalCenter: parent.verticalCenter
                    }
                    Txt {
                        text: root.label(item.modelData)
                        font.bold: item.modelData === App.presence
                        anchors.verticalCenter: parent.verticalCenter
                    }
                }
                background: Rectangle {
                    radius: Theme.radiusS
                    color: item.highlighted ? Theme.hover : "transparent"
                    border.width: item.visualFocus ? 2 : 0
                    border.color: Theme.focus
                }
            }
        }
    }
}
