import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// A scrolling page of the settings with a heading; children go below the heading.
ScrollView {
    id: root
    property string title
    default property alias content: col.data

    contentWidth: availableWidth
    clip: true
    ScrollBar.vertical: AppScrollBar {}

    ColumnLayout {
        id: col
        width: root.availableWidth - Theme.s3
        spacing: Theme.s4
        Txt {
            visible: root.title !== ""
            text: root.title
            font.bold: true
            font.pixelSize: Theme.fontLarge
            Layout.fillWidth: true
            Accessible.role: Accessible.Heading
        }
    }
}
