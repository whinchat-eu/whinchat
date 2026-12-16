import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

ScrollBar {
    id: root
    property bool night: false
    implicitWidth: 8
    contentItem: Rectangle {
        implicitWidth: 6
        radius: 3
        color: night ? Theme.sidebarMuted : Theme.muted
        opacity: root.active || root.hovered ? 0.7 : 0
        Behavior on opacity { NumberAnimation { duration: 150 } }
    }
}
