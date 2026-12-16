import QtQuick
import eu.whinchat.app

// One message. `m` is an entry of messagesJson plus `showSender` / `showDay`.
Column {
    id: root
    required property var m
    readonly property bool mine: m.fromMe
    readonly property color fg: mine ? Theme.bubbleOwnText : Theme.bubbleOtherText
    readonly property color fgMuted: mine ? Theme.bubbleOwnMuted : Theme.bubbleOtherMuted
    readonly property string statusText: m.failed ? App.tr("message-failed", App.revision)
        : m.pending ? App.tr("message-pending", App.revision) : ""

    spacing: 2
    Accessible.role: Accessible.StaticText
    Accessible.name: (mine ? App.tr("message-from-me", App.revision) : m.sender) + ", "
        + Util.clockTime(m.sentAtMs) + ": " + m.text + (statusText !== "" ? ", " + statusText : "")

    DaySeparator {
        visible: root.m.showDay
        height: visible ? 36 : 0
        width: root.width
        ms: root.m.sentAtMs
    }
    Item {
        width: root.width
        height: bubble.height + (root.m.showSender ? Theme.s2 : 0)

        Rectangle {
            id: bubble
            y: root.m.showSender ? Theme.s2 : 0
            x: root.mine ? root.width - width - Theme.s4 : Theme.s4
            width: Math.max(body.width, meta.implicitWidth, sender.visible ? sender.implicitWidth : 0) + 2 * Theme.s3
            height: content.implicitHeight + 2 * Theme.s2 + 2
            radius: Theme.radiusL
            color: root.mine ? Theme.bubbleOwn : Theme.bubbleOther
            border.width: root.mine || Theme.dark ? 0 : 1
            border.color: Theme.line

            Column {
                id: content
                x: Theme.s3
                y: Theme.s2
                spacing: 2
                Txt {
                    id: sender
                    visible: !root.mine && root.m.showSender
                    text: root.m.sender
                    color: Theme.dark ? Theme.link : Theme.focus
                    font.bold: true
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.NoWrap
                    height: visible ? implicitHeight : 0
                }
                TextEdit {
                    id: body
                    readonly property int maxWidth: Math.min(Theme.bubbleMax, root.width - 2 * Theme.s4 - 2 * Theme.s3)
                    width: Math.min(implicitWidth, maxWidth)
                    text: root.m.text
                    readOnly: true
                    selectByMouse: true
                    wrapMode: TextEdit.Wrap
                    textFormat: TextEdit.PlainText
                    color: root.fg
                    selectionColor: Theme.accent
                    selectedTextColor: Theme.accentText
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontBody
                    activeFocusOnTab: false
                    Accessible.ignored: true
                }
                Row {
                    id: meta
                    spacing: Theme.s1
                    anchors.right: parent.right
                    Icon {
                        visible: root.m.failed || root.m.pending
                        name: root.m.failed ? "warning-circle" : "clock"
                        size: 14
                        color: root.m.failed && !root.mine ? Theme.danger : root.fgMuted
                        anchors.verticalCenter: parent.verticalCenter
                    }
                    Txt {
                        text: root.statusText !== "" ? root.statusText : Util.clockTime(root.m.sentAtMs)
                        color: root.m.failed && !root.mine ? Theme.danger : root.fgMuted
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                    }
                }
            }
        }
    }
}
