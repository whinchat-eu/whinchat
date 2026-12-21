import QtQuick
import eu.whinchat.app

// Centred placeholder: an icon (or the bird), a title and an optional hint.
Column {
    property string glyph
    property string title
    property string hint
    property bool bird: false
    property bool night: false

    spacing: Theme.s3

    Brand {
        visible: bird
        size: Theme.px(88)
        night: Theme.dark || parent.night
        anchors.horizontalCenter: parent.horizontalCenter
    }
    Icon {
        visible: !bird && glyph !== ""
        name: glyph
        size: Theme.px(40)
        color: night ? Theme.sidebarMuted : Theme.muted
        anchors.horizontalCenter: parent.horizontalCenter
    }
    Txt {
        width: parent.width
        horizontalAlignment: Text.AlignHCenter
        text: title
        color: night ? Theme.sidebarText : Theme.text
        font.bold: true
        font.pixelSize: Theme.fontLarge
    }
    Txt {
        visible: hint !== ""
        width: parent.width
        horizontalAlignment: Text.AlignHCenter
        text: hint
        color: night ? Theme.sidebarMuted : Theme.muted
    }
}
