import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Asks for one short text (an area name). `suggestions` are offered as buttons.
AppDialog {
    id: root
    property string label
    property string okText
    property string initial: ""
    property var suggestions: []
    property int maxLength: 48
    readonly property string value: field.text.trim()
    signal accepted(string text)

    function ask(initialText) {
        initial = initialText || ""
        open()
    }
    function submit() {
        if (value === "")
            return
        close()
        accepted(value)
    }

    onAboutToShow: field.text = initial
    onOpened: {
        field.forceActiveFocus()
        field.selectAll()
    }

    Txt {
        text: root.label
        font.bold: true
        Layout.fillWidth: true
    }
    InputField {
        id: field
        maximumLength: root.maxLength
        Accessible.name: root.label
        Layout.fillWidth: true
        onAccepted: root.submit()
    }
    Flow {
        visible: root.suggestions.length > 0
        spacing: Theme.s2
        Layout.fillWidth: true
        Repeater {
            model: root.suggestions
            AppButton {
                required property string modelData
                kind: "ghost"
                text: modelData
                onClicked: {
                    field.text = modelData
                    field.forceActiveFocus()
                }
            }
        }
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        spacing: Theme.s2
        Item { Layout.fillWidth: true }
        AppButton {
            text: App.tr("dialog-cancel", App.revision)
            onClicked: root.close()
        }
        AppButton {
            kind: "primary"
            text: root.okText
            enabled: root.value !== ""
            onClicked: root.submit()
        }
    }
}
