import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Single choice. `choices` is [{value, label}]; emits picked(value). Extra
// ChoiceButtons can be added as children (they follow the generated ones).
ColumnLayout {
    id: root
    property string title
    property var choices: []
    property string current
    default property alias extra: flow.data
    signal picked(string value)

    spacing: Theme.s2

    Txt {
        visible: root.title !== ""
        text: root.title
        font.bold: true
        Layout.fillWidth: true
    }
    Flow {
        id: flow
        spacing: Theme.s2
        Layout.fillWidth: true
        Repeater {
            model: root.choices
            delegate: ChoiceButton {
                required property var modelData
                label: modelData.label
                on: modelData.value === root.current
                onClicked: root.picked(modelData.value)
            }
        }
    }
}
