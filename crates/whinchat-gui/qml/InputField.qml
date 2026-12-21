import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// Single-line field with an optional leading icon and a clear button.
TextField {
    id: root
    property string glyph
    property bool clearable: false
    property bool night: false
    property bool invalid: false

    implicitHeight: Theme.control
    leftPadding: glyph !== "" ? Theme.s2 + Theme.iconSize + Theme.s2 : Theme.s3
    rightPadding: clearable && text !== "" ? Theme.control : Theme.s3
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontBody
    color: night ? Theme.sidebarText : Theme.text
    placeholderTextColor: night ? Theme.sidebarMuted : Theme.muted
    selectByMouse: true
    verticalAlignment: TextInput.AlignVCenter

    background: Rectangle {
        radius: Theme.radiusM
        color: root.night ? Theme.sidebarField : Theme.card
        border.width: root.activeFocus || root.invalid ? 2 : 1
        border.color: root.invalid ? Theme.danger : root.activeFocus ? (root.night ? Theme.sidebarFocus : Theme.focus)
            : root.night ? Theme.sidebarOutline : Theme.outline
        Icon {
            visible: root.glyph !== ""
            name: root.glyph
            color: root.night ? Theme.sidebarMuted : Theme.muted
            x: Theme.s2
            anchors.verticalCenter: parent.verticalCenter
        }
    }
    IconButton {
        visible: root.clearable && root.text !== ""
        glyph: "x"
        tip: App.tr("field-clear", App.revision)
        night: root.night
        iconColor: night ? Theme.sidebarMuted : Theme.muted
        width: Theme.control - Theme.s2
        height: width
        anchors.right: parent.right
        anchors.rightMargin: 2
        anchors.verticalCenter: parent.verticalCenter
        onClicked: {
            root.clear()
            root.forceActiveFocus()
        }
    }
}
