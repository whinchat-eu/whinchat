import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Account colour: a palette of swatches plus a free hex field (#rrggbb, also
// #rgb or without #). `picked` carries a valid "#rrggbb" only.
ColumnLayout {
    id: root
    property string current
    readonly property bool hexInvalid: hexField.invalid
    signal picked(string color)

    spacing: Theme.s2

    // Applies the hex field; false (and the field shows the error) when invalid.
    function applyHex(text) {
        const hex = Util.normalizeHex(text)
        hexField.invalid = hex === ""
        if (hex === "")
            return false
        picked(hex)
        return true
    }

    Flow {
        spacing: Theme.s2
        Layout.fillWidth: true
        Repeater {
            model: Theme.accountPalette
            delegate: Button {
                id: swatch
                required property string modelData
                readonly property bool on: root.current.toLowerCase() === modelData.toLowerCase()
                implicitWidth: Theme.px(36)
                implicitHeight: Theme.px(36)
                hoverEnabled: true
                focusPolicy: Qt.StrongFocus
                Accessible.role: Accessible.RadioButton
                Accessible.name: modelData
                Accessible.checked: on
                ToolTip.text: modelData
                ToolTip.visible: hovered || visualFocus
                ToolTip.delay: 500
                onClicked: root.applyHex(modelData)
                background: Rectangle {
                    radius: width / 2
                    color: swatch.modelData
                    border.width: swatch.visualFocus ? 3 : swatch.on ? 3 : 1
                    border.color: swatch.visualFocus ? Theme.focus : swatch.on ? Theme.text : Theme.outline
                }
                contentItem: Item {
                    Icon {
                        visible: swatch.on
                        anchors.centerIn: parent
                        name: "check"
                        size: Theme.px(18)
                        color: Util.isLight(swatch.modelData) ? Theme.accentText : Theme.avatarText
                    }
                }
            }
        }
    }
    RowLayout {
        spacing: Theme.s3
        Layout.fillWidth: true
        AccountDot {
            accountColor: Util.normalizeHex(hexField.text) !== "" ? Util.normalizeHex(hexField.text) : root.current
            size: Theme.px(28)
            tip: false
            Accessible.ignored: true
        }
        InputField {
            id: hexField
            maximumLength: 7
            placeholderText: Theme.accountPalette[0]
            Accessible.name: App.tr("account-color-hex", App.revision)
            Layout.preferredWidth: Theme.px(140)
            font.family: Theme.fontFamily
            Binding on text {
                value: root.current
                when: !hexField.activeFocus
            }
            onTextEdited: invalid = false
            onActiveFocusChanged: if (!activeFocus) invalid = false
            onAccepted: root.applyHex(text)
            onEditingFinished: if (text.trim() !== "" && Util.normalizeHex(text) !== root.current.toLowerCase()) root.applyHex(text)
        }
        Txt {
            visible: hexField.invalid
            text: App.tr("account-color-invalid", App.revision)
            color: Theme.danger
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
    }
}
