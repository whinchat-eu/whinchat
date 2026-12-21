import QtQuick
import eu.whinchat.app

// Round avatar: initials, or an icon when `glyph` is set; optional presence dot.
Item {
    id: root
    property string name
    property string glyph
    property string presence
    property int size: Theme.avatarSize
    property color ringColor: Theme.canvas
    property bool night: false

    width: size
    height: size
    Accessible.ignored: true

    Rectangle {
        anchors.fill: parent
        radius: width / 2
        color: Theme.avatarColors[Util.hash(root.name) % Theme.avatarColors.length]
        Txt {
            visible: root.glyph === ""
            anchors.centerIn: parent
            text: Util.initials(root.name)
            color: Theme.avatarText
            font.bold: true
            font.pixelSize: root.size * 0.38
            wrapMode: Text.NoWrap
        }
        Icon {
            visible: root.glyph !== ""
            anchors.centerIn: parent
            name: root.glyph
            color: Theme.avatarText
            size: root.size * 0.5
        }
    }
    PresenceDot {
        visible: root.presence !== ""
        presence: root.presence
        ringColor: root.ringColor
        night: root.night
        size: Math.max(14, root.size * 0.38)
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.rightMargin: -2
        anchors.bottomMargin: -2
    }
}
