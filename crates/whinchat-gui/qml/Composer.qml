import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Message input: Enter sends, Shift+Enter inserts a line break.
Rectangle {
    id: root
    property bool active: true

    function focusInput() {
        input.forceActiveFocus()
    }
    function send() {
        const t = input.text.trim()
        if (t === "" || !active)
            return
        App.sendMessage(t)
        input.clear()
    }

    color: Theme.panel
    implicitHeight: row.implicitHeight + 2 * Theme.s3

    Rectangle {
        width: parent.width
        height: 1
        color: Theme.line
    }
    RowLayout {
        id: row
        anchors.fill: parent
        anchors.margins: Theme.s3
        spacing: Theme.s2

        ScrollView {
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(input.implicitHeight, 140)
            Layout.alignment: Qt.AlignBottom
            TextArea {
                id: input
                enabled: root.active
                wrapMode: TextEdit.Wrap
                selectByMouse: true
                font.family: Theme.fontFamily
                font.pixelSize: Theme.fontBody
                color: Theme.text
                placeholderText: App.tr("composer-placeholder", App.revision)
                placeholderTextColor: Theme.muted
                selectionColor: Theme.accent
                selectedTextColor: Theme.accentText
                topPadding: Theme.s3 - 2
                bottomPadding: Theme.s3 - 2
                leftPadding: Theme.s3
                rightPadding: Theme.s3
                Accessible.name: App.tr("composer-placeholder", App.revision)
                background: Rectangle {
                    radius: Theme.radiusM
                    color: Theme.card
                    border.width: input.activeFocus ? 2 : 1
                    border.color: input.activeFocus ? Theme.focus : Theme.outline
                }
                Keys.onPressed: event => {
                    const enter = event.key === Qt.Key_Return || event.key === Qt.Key_Enter
                    if (enter && !(event.modifiers & Qt.ShiftModifier) && !input.inputMethodComposing) {
                        event.accepted = true
                        root.send()
                    }
                }
            }
        }
        IconButton {
            id: sendButton
            Layout.alignment: Qt.AlignBottom
            enabled: root.active && input.text.trim() !== ""
            glyph: "paper-plane-right"
            tip: App.tr("composer-send-hint", App.revision)
            Accessible.name: App.tr("composer-send", App.revision)
            iconColor: Theme.accentText
            onClicked: {
                root.send()
                root.focusInput()
            }
            background: Rectangle {
                radius: Theme.radiusM
                opacity: sendButton.enabled ? 1 : 0.4
                color: sendButton.down ? Theme.accentPress : sendButton.hovered ? Theme.accentHover : Theme.accent
                border.width: sendButton.visualFocus ? 3 : 0
                border.color: Theme.focus
            }
        }
    }
}
