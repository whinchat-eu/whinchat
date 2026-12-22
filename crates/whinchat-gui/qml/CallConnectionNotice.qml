import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// What the other side can see of this computer: a direct connection shows its IP address, a
// relayed one does not. Nothing is said before the route is made, except that "Hide my IP
// address" is in force (then only a relay is used, so the address is hidden from the start).
RowLayout {
    id: root
    property string connection: "unknown"
    property bool hideIp: false
    readonly property string key: connection === "unknown" && hideIp ? "hidden" : connection
    objectName: "callConnection"
    visible: connection === "direct" || connection === "relayed" || hideIp
    spacing: Theme.s2
    Accessible.role: Accessible.StaticText
    Accessible.name: App.tr("call-connection-" + key, App.revision)

    Icon {
        name: root.key === "direct" ? "warning-circle" : "shield-check"
        color: root.key === "direct" ? Theme.warn : Theme.text
        Layout.alignment: Qt.AlignTop
    }
    Txt {
        text: App.tr("call-connection-" + root.key, App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
}
