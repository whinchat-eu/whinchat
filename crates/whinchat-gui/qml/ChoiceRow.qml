import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Segmented single choice. `choices` is [{value, label}]; emits picked(value).
ColumnLayout {
    id: root
    property string title
    property var choices: []
    property string current
    signal picked(string value)

    spacing: Theme.s2

    Txt {
        text: root.title
        font.bold: true
        Layout.fillWidth: true
    }
    Row {
        spacing: Theme.s2
        Layout.fillWidth: true
        Repeater {
            model: root.choices
            delegate: Button {
                id: seg
                required property var modelData
                readonly property bool on: modelData.value === root.current

                implicitHeight: Theme.control
                implicitWidth: Math.max(88, label.implicitWidth + 2 * Theme.s4)
                hoverEnabled: true
                focusPolicy: Qt.StrongFocus
                checkable: true
                checked: on
                Accessible.role: Accessible.RadioButton
                Accessible.name: modelData.label
                Accessible.checked: on
                onClicked: root.picked(modelData.value)

                background: Rectangle {
                    radius: Theme.radiusM
                    color: seg.on ? Theme.accent : seg.hovered ? Theme.hover : Theme.card
                    border.width: seg.visualFocus ? 3 : 1
                    border.color: seg.visualFocus ? Theme.focus : seg.on ? Theme.accent : Theme.outline
                }
                contentItem: Item {
                    Txt {
                        id: label
                        anchors.centerIn: parent
                        text: seg.modelData.label
                        color: seg.on ? Theme.accentText : Theme.text
                        font.bold: seg.on
                        wrapMode: Text.NoWrap
                    }
                }
            }
        }
    }
}
