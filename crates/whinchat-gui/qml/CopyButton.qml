import QtQuick
import eu.whinchat.app

// Copies `value` to the clipboard and shows "Copied" for a moment.
AppButton {
    id: root
    property string value
    property string label
    property bool done: false

    glyph: done ? "check" : "copy"
    text: done ? App.tr("copied", App.revision) : label
    onClicked: {
        clip.text = value
        clip.selectAll()
        clip.copy()
        done = true
        reset.restart()
    }
    Timer { id: reset; interval: 1800; onTriggered: root.done = false }
    TextEdit { id: clip; visible: false }
}
