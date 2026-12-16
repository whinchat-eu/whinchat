import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Message input: Enter sends and Shift+Enter inserts a line break, or with the setting
// `sendMode` `ctrl-enter` Ctrl+Enter sends and Enter breaks the line. The chip inside the
// field names the account the message goes out as. One composer per pane of the split view.
Rectangle {
    id: root
    property bool active: true
    // The account is not connected: the history is read from the cache and nothing can be sent.
    property bool offline: false
    property string accountId: App.currentAccountId
    property string convId: App.currentConvId
    property string accountName: App.currentAccountName
    property string accountColor: App.currentAccountColor
    property string accountAbbr: App.currentAccountAbbr
    // The account's helper process: only while it runs can something be sent. What was
    // typed stays in the field and goes out once it runs again.
    property string processState: App.currentProcessState
    property string processText: App.currentProcessText
    readonly property bool processOk: processState === "" || processState === "running"
    readonly property bool usable: active && !offline && processOk
    readonly property bool ctrlToSend: App.sendMode === "ctrl-enter"
    readonly property alias input: input

    function focusInput() {
        input.forceActiveFocus()
    }
    function send() {
        const t = input.text.trim()
        if (t === "" || !usable)
            return
        App.sendMessage(accountId, convId, t)
        input.clear()
    }

    color: Theme.panel
    implicitHeight: row.implicitHeight + 2 * Theme.s3 + hint.height

    Rectangle {
        width: parent.width
        height: 1
        color: Theme.line
    }
    Item {
        id: hint
        width: parent.width
        height: root.processOk ? 0 : hintText.implicitHeight + Theme.s2 * 2
        visible: !root.processOk
        Accessible.role: Accessible.AlertMessage
        Accessible.name: hintText.text
        Txt {
            id: hintText
            x: Theme.s3
            y: Theme.s2
            width: parent.width - 2 * Theme.s3
            text: App.tr("process-composer-hint", App.revision) + " " + root.processText
            color: Theme.warn
            font.pixelSize: Theme.fontSmall
        }
    }
    RowLayout {
        id: row
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.top: hint.bottom
        anchors.margins: Theme.s3
        spacing: Theme.s2

        Rectangle {
            id: frame
            Layout.fillWidth: true
            Layout.alignment: Qt.AlignBottom
            implicitHeight: chip.implicitHeight + Math.min(input.implicitHeight, Theme.px(140)) + Theme.s2 + 2
            radius: Theme.radiusM
            color: Theme.card
            opacity: root.processOk ? 1 : 0.6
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
                    accountColor: root.accountColor
                    abbr: root.accountAbbr
                    label: root.accountName
                    size: Theme.px(14)
                    tip: false
                }
                Txt {
                    id: writingAs
                    text: App.trArgs("composer-writing-as", JSON.stringify({ account: root.accountName }), App.revision)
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
                    enabled: root.usable
                    wrapMode: TextEdit.Wrap
                    selectByMouse: true
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontBody
                    color: Theme.text
                    placeholderText: App.tr(root.offline ? "cache-composer-offline" : "composer-placeholder", App.revision)
                    placeholderTextColor: Theme.muted
                    selectionColor: Theme.accent
                    selectedTextColor: Theme.accentText
                    topPadding: Theme.s1
                    bottomPadding: Theme.s2
                    leftPadding: Theme.s3
                    rightPadding: Theme.s3
                    Accessible.name: App.tr("composer-placeholder", App.revision) + ", " + writingAs.text
                    Accessible.description: App.tr(root.ctrlToSend ? "shortcut-send-ctrl-hint" : "composer-send-hint", App.revision)
                    Accessible.role: Accessible.EditableText
                    background: null
                    Keys.onPressed: event => {
                        const enter = event.key === Qt.Key_Return || event.key === Qt.Key_Enter
                        const ctrl = (event.modifiers & Qt.ControlModifier) !== 0
                        const shift = (event.modifiers & Qt.ShiftModifier) !== 0
                        // Ctrl+Enter sends in both modes; plain Enter only in the default one.
                        if (enter && !input.inputMethodComposing && (ctrl || (!root.ctrlToSend && !shift))) {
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
            enabled: root.usable && input.text.trim() !== ""
            glyph: "paper-plane-right"
            tip: App.tr(root.ctrlToSend ? "shortcut-send-ctrl-hint" : "composer-send-hint", App.revision)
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
