import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app
import "CallUtil.js" as CallUtil

// Three bars for the quality of the connection (unknown shows none). The word is the accessible
// name and the tooltip; colour is only a second cue.
Item {
    id: root
    property string quality: "unknown"
    property int rttMs: -1
    readonly property int lit: CallUtil.bars(quality)
    readonly property string label: App.trArgs("call-quality-label", JSON.stringify({ quality: App.tr("call-quality-" + quality, App.revision) }), App.revision)

    implicitWidth: Theme.px(22)
    implicitHeight: Theme.px(16)
    Accessible.role: Accessible.StaticText
    Accessible.name: label

    Row {
        anchors.bottom: parent.bottom
        spacing: Theme.px(2)
        Repeater {
            model: 3
            delegate: Rectangle {
                required property int index
                width: Theme.px(5)
                height: Theme.px(6 + 5 * index)
                radius: 1
                anchors.bottom: parent.bottom
                color: index < root.lit
                    ? (root.quality === "poor" ? Theme.danger : root.quality === "fair" ? Theme.warn : Theme.text)
                    : Theme.line
            }
        }
    }
    HoverHandler { id: hover }
    ToolTip.text: root.label + (root.rttMs >= 0 ? " · " + root.rttMs + " ms" : "")
    ToolTip.visible: hover.hovered
    ToolTip.delay: 500
}
