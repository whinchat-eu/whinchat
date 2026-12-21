import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// A slider that follows the theme: groove, handle and a focus ring on the handle. Arrow keys
// move it by `stepSize`; `committed(value)` fires when the person lets go or leaves a key.
Slider {
    id: root
    signal committed(real value)

    implicitHeight: Theme.control
    implicitWidth: Theme.px(240)
    focusPolicy: Qt.StrongFocus
    activeFocusOnTab: true
    hoverEnabled: true
    Accessible.role: Accessible.Slider
    onPressedChanged: if (!pressed) committed(value)
    onMoved: if (!pressed) committed(value)

    background: Rectangle {
        x: root.leftPadding
        y: root.topPadding + root.availableHeight / 2 - height / 2
        width: root.availableWidth
        height: Theme.px(6)
        radius: height / 2
        color: Theme.line
        Rectangle {
            width: root.visualPosition * parent.width
            height: parent.height
            radius: parent.radius
            color: Theme.accent
        }
    }
    handle: Rectangle {
        x: root.leftPadding + root.visualPosition * (root.availableWidth - width)
        y: root.topPadding + root.availableHeight / 2 - height / 2
        width: Theme.touchMin * 0.75
        height: width
        radius: width / 2
        color: root.pressed ? Theme.accentPress : Theme.accent
        border.width: root.visualFocus ? 3 : 2
        border.color: root.visualFocus ? Theme.focus : Theme.outline
    }
}
