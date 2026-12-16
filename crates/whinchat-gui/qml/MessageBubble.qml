import QtQuick
import eu.whinchat.app

// One message; the roles are those of MessagesModel. `prev` is the row above (or null).
Column {
    id: root
    required property var model            // `id` cannot be a property name, so read model.id
    required property string sender
    required property string text
    required property double sentAtMs
    required property bool fromMe
    required property bool pending
    required property bool failed
    required property bool externalUnlocked
    property var prev: null
    // The conversation of the pane the message is in.
    property string accountId: App.currentAccountId
    property string convId: App.currentConvId
    property bool linkPreviews: App.currentCapLinkPreviews
    // The jump of a search hit marks the message for a moment.
    property bool highlighted: false
    // Shown from the local cache only (the account is offline); the role is absent in older mocks.
    readonly property bool cached: model.cached === true
    readonly property bool showDay: sentAtMs > 0 && (!prev || !Util.sameDay(prev.sentAtMs, sentAtMs))
    readonly property bool showSender: !fromMe && (!prev || prev.fromMe || prev.sender !== sender || !Util.sameDay(prev.sentAtMs, sentAtMs))
    readonly property var externals: Util.externalUrls(text).filter(e => e.kind !== "link" || root.linkPreviews)
    readonly property bool mine: fromMe
    readonly property int extWidth: Math.min(320, Theme.bubbleMax, root.width - 2 * Theme.s4 - 2 * Theme.s3)
    readonly property color fg: mine ? Theme.bubbleOwnText : Theme.bubbleOtherText
    readonly property color fgMuted: mine ? Theme.bubbleOwnMuted : Theme.bubbleOtherMuted
    readonly property string statusText: failed ? App.tr("message-failed", App.revision)
        : pending ? App.tr("message-pending", App.revision) : cached ? App.tr("cache-message-cached", App.revision) : ""

    spacing: 2
    Accessible.role: Accessible.StaticText
    Accessible.name: (mine ? App.tr("message-from-me", App.revision) : sender) + ", "
        + Util.clockTime(sentAtMs) + ": " + text + (statusText !== "" ? ", " + statusText : "")

    DaySeparator {
        visible: root.showDay
        height: visible ? Theme.px(Theme.compact ? 28 : 36) : 0
        width: root.width
        ms: root.sentAtMs
    }
    Item {
        width: root.width
        height: bubble.height + (root.showSender ? Theme.bubblePad : 0)

        Rectangle {
            id: bubble
            y: root.showSender ? Theme.bubblePad : 0
            x: root.mine ? root.width - width - Theme.s4 : Theme.s4
            width: Math.max(body.width, meta.implicitWidth, senderText.visible ? senderText.implicitWidth : 0,
                             root.externals.length > 0 ? root.extWidth : 0) + 2 * Theme.s3
            height: content.implicitHeight + 2 * Theme.bubblePad + 2
            radius: Theme.radiusL
            color: root.mine ? Theme.bubbleOwn : Theme.bubbleOther
            border.width: root.highlighted ? 3 : root.mine || (Theme.dark && !Theme.highContrast) ? 0 : 1
            border.color: root.highlighted ? Theme.focus : Theme.line

            Column {
                id: content
                x: Theme.s3
                y: Theme.bubblePad
                spacing: 2
                Txt {
                    id: senderText
                    visible: !root.mine && root.showSender
                    text: root.sender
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
                    text: root.text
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
                Repeater {
                    model: root.externals
                    delegate: ExternalContent {
                        required property var modelData
                        width: root.extWidth
                        url: modelData.url
                        accountId: root.accountId
                        convId: root.convId
                        kind: modelData.kind
                        messageId: root.model ? String(root.model.id) : ""
                        unlocked: root.externalUnlocked
                        fg: root.fg
                        fgMuted: root.fgMuted
                        panelColor: root.mine ? Qt.rgba(1, 1, 1, 0.14) : Theme.hover
                    }
                }
                Row {
                    id: meta
                    spacing: Theme.s1
                    anchors.right: parent.right
                    Icon {
                        visible: root.failed || root.pending
                        name: root.failed ? "warning-circle" : "clock"
                        size: Theme.px(14)
                        color: root.failed && !root.mine ? Theme.danger : root.fgMuted
                        anchors.verticalCenter: parent.verticalCenter
                    }
                    Txt {
                        text: root.statusText !== "" ? root.statusText : Util.clockTime(root.sentAtMs)
                        color: root.failed && !root.mine ? Theme.danger : root.fgMuted
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                    }
                }
            }
        }
    }
}
