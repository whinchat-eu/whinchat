import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// A labelled on/off switch with an optional explanation. The state follows
// `value` (the model); `toggledTo` fires on user input only.
Switch {
    id: root
    property string label
    property string hint
    property bool value: false
    signal toggledTo(bool on)

    checked: value

    implicitHeight: Math.max(Theme.control, texts.implicitHeight + 2 * Theme.s2)
    leftPadding: 0
    rightPadding: 0
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    Accessible.name: label
    Accessible.description: hint
    onToggled: {
        const want = checked
        checked = Qt.binding(() => root.value)   // a click breaks the binding; restore it
        root.toggledTo(want)
    }

    indicator: Rectangle {
        x: root.width - width
        y: (root.height - height) / 2
        implicitWidth: 44
        implicitHeight: 24
        radius: height / 2
        color: root.checked ? Theme.accent : Theme.card
        border.width: root.visualFocus ? 3 : 2
        border.color: root.visualFocus ? Theme.focus : root.checked ? Theme.accent : Theme.outline
        Rectangle {
            x: root.checked ? parent.width - width - 4 : 4
            y: 4
            width: 16
            height: 16
            radius: 8
            color: root.checked ? Theme.accentText : Theme.text
            Behavior on x { NumberAnimation { duration: Theme.ms(100) } }
        }
    }
    contentItem: Column {
        id: texts
        spacing: 2
        rightPadding: 44 + Theme.s3
        Txt {
            width: parent.width - 44 - Theme.s3
            text: root.label
            color: root.enabled ? Theme.text : Theme.muted
        }
        Txt {
            visible: root.hint !== ""
            width: parent.width - 44 - Theme.s3
            text: root.hint
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
        }
    }
}
