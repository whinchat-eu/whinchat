import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Shown while the connection is not "connected".
Rectangle {
    readonly property bool offline: App.connection === "offline"

    visible: App.connection === "reconnecting" || offline
    color: Theme.warnBg
    implicitHeight: visible ? Math.max(Theme.control - Theme.s2, row.implicitHeight + Theme.s3) : 0
    Accessible.role: Accessible.AlertMessage
    Accessible.name: label.text

    RowLayout {
        id: row
        anchors.fill: parent
        anchors.leftMargin: Theme.s4
        anchors.rightMargin: Theme.s4
        spacing: Theme.s2
        Icon {
            name: offline ? "wifi-slash" : "arrow-clockwise"
            color: Theme.warn
            size: Theme.px(18)
        }
        Txt {
            id: label
            text: App.tr(offline ? "connection-offline" : "connection-reconnecting", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
        }
    }
}
