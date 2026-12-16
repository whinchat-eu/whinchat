import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Message input: Enter sends, Shift+Enter inserts a line break. The chip inside the field
// names the account the message goes out as.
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
        App.sendMessage(App.currentAccountId, App.currentConvId, t)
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

        Rectangle {
            id: frame
            Layout.fillWidth: true
            Layout.alignment: Qt.AlignBottom
            implicitHeight: chip.implicitHeight + Math.min(input.implicitHeight, 140) + Theme.s2 + 2
            radius: Theme.radiusM
            color: Theme.card
            border.width: input.activeFocus ? 2 : 1
            border.color: input.activeFocus ? Theme.focus : Theme.outline

            RowLayout {
                id: chip
                x: Theme.s3
                y: Theme.s2
                spacing: Theme.s2
                Accessible.role: Accessible.StaticText
                Accessible.name: writingAs.text
                AccountDot {
                    accountColor: App.currentAccountColor
                    abbr: App.currentAccountAbbr
                    label: App.currentAccountName
                    size: 14
                    tip: false
                }
                Txt {
                    id: writingAs
                    text: App.trArgs("composer-writing-as", JSON.stringify({ account: App.currentAccountName }), App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.NoWrap
                }
            }
            ScrollView {
                anchors.top: chip.bottom
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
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
                    topPadding: Theme.s1
                    bottomPadding: Theme.s2
                    leftPadding: Theme.s3
                    rightPadding: Theme.s3
                    Accessible.name: App.tr("composer-placeholder", App.revision) + ", " + writingAs.text
                    background: null
                    Keys.onPressed: event => {
                        const enter = event.key === Qt.Key_Return || event.key === Qt.Key_Enter
                        if (enter && !(event.modifiers & Qt.ShiftModifier) && !input.inputMethodComposing) {
                            event.accepted = true
                            root.send()
                        }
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
