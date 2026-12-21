import QtQuick
import eu.whinchat.app

// Status marker; the icon shape differs per state so colour is never the only cue.
Rectangle {
    id: root
    property string presence
    property int size: Theme.px(14)
    property color ringColor: Theme.canvas
    property bool night: false

    width: size
    height: size
    radius: size / 2
    color: ringColor
    Accessible.ignored: true

    Icon {
        anchors.centerIn: parent
        size: root.size - 2
        name: Theme.presenceIcon(root.presence)
        color: Theme.presenceColor(root.presence, root.night)
    }
}
