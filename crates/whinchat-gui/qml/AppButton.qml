import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// Text button: kind is "primary" (orange), "danger" (red, for the final step of a risky action),
// "secondary" (outlined) or "ghost".
Button {
    id: root
    property string kind: "secondary"
    property string glyph
    property bool night: false
    readonly property color fg: kind === "primary" ? Theme.accentText
        : kind === "danger" ? Theme.dangerOn
        : night ? Theme.sidebarText : kind === "ghost" ? Theme.link : Theme.text

    // From the label's natural width, not the row's: the row follows the button's width.
    implicitHeight: Math.max(Theme.control, row.implicitHeight + topPadding + bottomPadding)
    implicitWidth: Math.max(Theme.control, (icon.visible ? icon.width + row.spacing : 0) + label.implicitWidth + 2 * Theme.s4)
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    Keys.onReturnPressed: if (enabled) clicked()
    Keys.onEnterPressed: if (enabled) clicked()

    background: Rectangle {
        radius: Theme.radiusM
        opacity: root.enabled ? 1 : 0.5
        color: root.kind === "primary"
            ? (root.down ? Theme.accentPress : root.hovered ? Theme.accentHover : Theme.accent)
            : root.kind === "danger"
            ? (root.down ? Qt.darker(Theme.dangerFill, 1.2) : root.hovered ? Qt.lighter(Theme.dangerFill, 1.1) : Theme.dangerFill)
            : root.down ? (root.night ? Theme.sidebarSelected : Theme.press)
            : root.hovered ? (root.night ? Theme.sidebarHover : Theme.hover) : "transparent"
        border.width: root.visualFocus ? 3 : root.kind === "secondary" ? 1 : 0
        border.color: root.visualFocus ? (root.night ? Theme.sidebarFocus : Theme.focus)
            : root.night ? Theme.sidebarOutline : Theme.outline
    }
    contentItem: Item {
        implicitWidth: row.implicitWidth
        implicitHeight: row.implicitHeight
        Row {
            id: row
            anchors.centerIn: parent
            spacing: Theme.s2
            opacity: root.enabled ? 1 : 0.5
            Icon {
                id: icon
                visible: root.glyph !== ""
                name: root.glyph
                color: root.fg
                anchors.verticalCenter: parent.verticalCenter
            }
            Txt {
                id: label
                text: root.text
                color: root.fg
                font.bold: true
                // A label longer than a narrow button wraps instead of running out on both sides.
                width: Math.min(implicitWidth, root.availableWidth - (icon.visible ? icon.width + row.spacing : 0))
                wrapMode: Text.Wrap
                horizontalAlignment: Text.AlignHCenter
                anchors.verticalCenter: parent.verticalCenter
            }
        }
    }
}
