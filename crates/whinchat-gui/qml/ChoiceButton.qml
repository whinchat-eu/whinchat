import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// One segment of a single choice (radio semantics).
Button {
    id: seg
    property string label
    property bool on: false

    implicitHeight: Theme.control
    implicitWidth: Math.max(88, text.implicitWidth + 2 * Theme.s4)
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    Keys.onReturnPressed: if (enabled) clicked()
    Keys.onEnterPressed: if (enabled) clicked()
    checkable: true
    checked: on
    Accessible.role: Accessible.RadioButton
    Accessible.name: label
    Accessible.checked: on

    background: Rectangle {
        radius: Theme.radiusM
        color: seg.on ? Theme.accent : seg.hovered ? Theme.hover : Theme.card
        border.width: seg.visualFocus ? 3 : 1
        border.color: seg.visualFocus ? Theme.focus : seg.on ? Theme.accent : Theme.outline
    }
    contentItem: Item {
        Txt {
            id: text
            anchors.centerIn: parent
            text: seg.label
            color: seg.on ? Theme.accentText : Theme.text
            font.bold: seg.on
            wrapMode: Text.NoWrap
        }
    }
}
