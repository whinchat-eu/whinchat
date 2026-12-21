import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// A small text button of the formatting bar: the label shows the effect (bold B, italic I, ...);
// `tip` is both the tooltip and the accessible name.
Button {
    id: root
    property string label
    property string tip
    property bool markBold: false
    property bool markItalic: false
    property bool markUnderline: false
    property bool markStrike: false
    property bool mono: false
    property color labelColor: Theme.text

    implicitHeight: Theme.control
    implicitWidth: Math.max(Theme.control, textItem.implicitWidth + 2 * Theme.s2)
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    Keys.onReturnPressed: if (enabled) clicked()
    Keys.onEnterPressed: if (enabled) clicked()
    Accessible.name: tip
    Accessible.role: checkable ? Accessible.CheckBox : Accessible.Button
    Accessible.checked: checked
    ToolTip.text: tip
    ToolTip.visible: (hovered || visualFocus) && tip !== ""
    ToolTip.delay: 600

    background: Rectangle {
        radius: Theme.radiusM
        color: root.checked ? Theme.press : root.down ? Theme.press : root.hovered ? Theme.hover : "transparent"
        border.width: root.visualFocus ? 2 : 0
        border.color: Theme.focus
    }
    contentItem: Item {
        Txt {
            id: textItem
            anchors.centerIn: parent
            text: root.label
            color: root.labelColor
            opacity: root.enabled ? 1 : 0.4
            wrapMode: Text.NoWrap
            font.bold: root.markBold
            font.italic: root.markItalic
            font.underline: root.markUnderline
            font.strikeout: root.markStrike
            font.family: root.mono ? "monospace" : Theme.fontFamily
        }
    }
}
