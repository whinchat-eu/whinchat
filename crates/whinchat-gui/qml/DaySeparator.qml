import QtQuick
import eu.whinchat.app

// "Today", "Yesterday" or the long date, centred between two rules. With a `caption` it shows that
// instead (the line "New" above the first unread message), in the accent colour with `accent`.
Item {
    id: root
    property double ms
    property string caption: ""
    property bool accent: false

    readonly property string label: caption !== "" ? caption : Util.sameDay(ms, Date.now()) ? App.tr("time-today", App.revision)
        : Util.sameDay(ms, yesterday()) ? App.tr("time-yesterday", App.revision)
        : Util.longDate(ms)

    // The calendar day before today; "now - 24 h" misses it after a 23-hour DST day.
    function yesterday() {
        const d = new Date()
        d.setDate(d.getDate() - 1)
        return d.getTime()
    }

    height: Theme.px(Theme.compact ? 28 : 36)
    Accessible.role: Accessible.StaticText
    Accessible.name: label

    Rectangle {
        anchors.verticalCenter: parent.verticalCenter
        width: parent.width
        height: root.accent ? 2 : 1
        color: root.accent ? Theme.accent : Theme.line
    }
    Rectangle {
        anchors.centerIn: parent
        width: text.implicitWidth + 2 * Theme.s3
        height: text.implicitHeight + Theme.s2
        radius: height / 2
        color: Theme.canvas
        border.width: root.accent ? 2 : 0
        border.color: Theme.accent
        Txt {
            id: text
            anchors.centerIn: parent
            text: root.label
            color: root.accent ? Theme.text : Theme.muted
            font.bold: root.accent
            font.pixelSize: Theme.fontSmall
            wrapMode: Text.NoWrap
        }
    }
}
