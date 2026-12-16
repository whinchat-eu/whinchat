import QtQuick
import eu.whinchat.app

// "Today", "Yesterday" or the long date, centred between two rules.
Item {
    id: root
    property double ms

    readonly property string label: Util.sameDay(ms, Date.now()) ? App.tr("time-today", App.revision)
        : Util.sameDay(ms, Date.now() - 86400000) ? App.tr("time-yesterday", App.revision)
        : Util.longDate(ms)

    height: 36
    Accessible.role: Accessible.StaticText
    Accessible.name: label

    Rectangle {
        anchors.verticalCenter: parent.verticalCenter
        width: parent.width
        height: 1
        color: Theme.line
    }
    Rectangle {
        anchors.centerIn: parent
        width: text.implicitWidth + 2 * Theme.s3
        height: text.implicitHeight + Theme.s2
        radius: height / 2
        color: Theme.canvas
        Txt {
            id: text
            anchors.centerIn: parent
            text: root.label
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            wrapMode: Text.NoWrap
        }
    }
}
