import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// A round control of a call: an icon in a disc, with a tooltip that is also its accessible name.
// `active` is a toggle that is on (muted, camera off, sharing); `kind` "danger" is hang up.
Button {
    id: root
    property string glyph
    property string tip
    property bool active: false
    property string kind: "normal"
    property int diameter: Theme.px(48)

    implicitWidth: diameter
    implicitHeight: diameter
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    Keys.onReturnPressed: if (enabled) clicked()
    Keys.onEnterPressed: if (enabled) clicked()
    Accessible.name: tip
    Accessible.checkable: kind !== "danger"
    Accessible.checked: active
    ToolTip.text: tip
    ToolTip.visible: (hovered || visualFocus) && tip !== ""
    ToolTip.delay: 500

    background: Rectangle {
        radius: width / 2
        opacity: root.enabled ? 1 : 0.5
        color: root.kind === "danger" ? (root.down ? Qt.darker(Theme.dangerFill, 1.2) : root.hovered ? Qt.lighter(Theme.dangerFill, 1.1) : Theme.dangerFill)
            : root.active ? Theme.accent
            : root.down ? Theme.press : root.hovered ? Theme.hover : Theme.card
        border.width: root.visualFocus ? 3 : 1
        border.color: root.visualFocus ? Theme.focus : Theme.outline
    }
    contentItem: Item {
        Icon {
            anchors.centerIn: parent
            name: root.glyph
            size: Theme.px(24)
            color: root.kind === "danger" ? Theme.dangerOn : root.active ? Theme.accentText : Theme.text
        }
    }
}
