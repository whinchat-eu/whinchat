import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// What the other side can see of this computer: a direct connection shows its IP address, a
// relayed one does not. Nothing is said before the route is made.
RowLayout {
    id: root
    property string connection: "unknown"
    objectName: "callConnection"
    visible: connection === "direct" || connection === "relayed"
    spacing: Theme.s2
    Accessible.role: Accessible.StaticText
    Accessible.name: App.tr("call-connection-" + connection, App.revision)

    Icon {
        name: root.connection === "direct" ? "warning-circle" : "shield-check"
        color: root.connection === "direct" ? Theme.warn : Theme.text
        Layout.alignment: Qt.AlignTop
    }
    Txt {
        text: App.tr("call-connection-" + root.connection, App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
}
