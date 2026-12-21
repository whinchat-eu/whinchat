import QtQuick
import eu.whinchat.app

// The round picture of a contact: initials on the colour the person chose (or one made from the
// name). `choice` is one of the names of `choices`, or empty.
Item {
    id: root
    property string name
    property string choice
    property int size: Theme.avatarSize
    readonly property var choices: ["", "blue", "green", "orange", "pink", "purple", "teal", "red", "gray"]
    readonly property color fill: {
        const at = choices.indexOf(choice)
        const list = Theme.avatarColors
        return at > 0 ? list[(at - 1) % list.length] : list[Util.hash(name) % list.length]
    }

    width: size
    height: size
    Accessible.ignored: true
    Rectangle {
        anchors.fill: parent
        radius: width / 2
        color: root.fill
        Txt {
            anchors.centerIn: parent
            text: Util.initials(root.name)
            color: Theme.avatarText
            font.bold: true
            font.pixelSize: root.size * 0.38
            wrapMode: Text.NoWrap
        }
    }
}
