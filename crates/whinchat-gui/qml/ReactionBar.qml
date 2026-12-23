import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// The reactions of a message as chips (emoji and count); the ones the person gave are
// highlighted. A click gives or takes back the own one when `canReact` is on, and the
// plus button asks for another emoji. `reactions` is the array of the `reactionsJson` role.
Flow {
    id: root
    property var reactions: []
    property bool canReact: true
    property color fg: Theme.text
    property color panelColor: Theme.hover
    signal toggled(string emoji, bool add)
    signal addRequested(Item anchorItem)

    spacing: Theme.s1
    visible: reactions.length > 0

    Repeater {
        model: root.reactions
        delegate: Button {
            id: chip
            required property var modelData
            readonly property bool mine: modelData.mine === true
            hoverEnabled: true
            focusPolicy: Qt.ClickFocus   // the message menu is the keyboard way (docs/shortcuts.md)
            enabled: root.canReact
            implicitHeight: Theme.touchMin
            implicitWidth: label.implicitWidth + 2 * Theme.s2
            onClicked: root.toggled(modelData.emoji, !mine)
            Keys.onReturnPressed: if (enabled) clicked()
            Accessible.role: Accessible.CheckBox
            Accessible.checkable: true
            Accessible.checked: mine
            Accessible.name: App.trArgs(mine ? "reaction-name-mine" : "reaction-name",
                                        JSON.stringify({ emoji: modelData.emoji, count: modelData.count }), App.revision)
            background: Rectangle {
                radius: height / 2
                color: chip.mine ? Theme.accent : root.panelColor
                opacity: chip.enabled || chip.mine ? 1 : 0.8
                border.width: chip.visualFocus ? 3 : chip.mine ? 0 : 1
                border.color: chip.visualFocus ? Theme.focus : Theme.line
            }
            contentItem: Text {
                id: label
                text: chip.modelData.emoji + " " + chip.modelData.count
                textFormat: Text.PlainText   // the emoji is the sender's text
                color: chip.mine ? Theme.accentText : root.fg
                font.family: Theme.fontFamily
                font.pixelSize: Theme.fontBody
                font.bold: chip.mine
                verticalAlignment: Text.AlignVCenter
                horizontalAlignment: Text.AlignHCenter
            }
        }
    }
    IconButton {
        visible: root.canReact
        glyph: "smiley"
        focusPolicy: Qt.ClickFocus
        tip: App.tr("reaction-add", App.revision)
        width: Theme.touchMin
        height: Theme.touchMin
        iconColor: root.fg
        onClicked: root.addRequested(this)
    }
}
