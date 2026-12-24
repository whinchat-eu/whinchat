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
    // What the backend of the account offers (the entry of Messaging.capsJson), and the files in flight.
    property var caps: ({})
    property var transfers: []
    // The message cursor of the list (Ctrl+Up/Down) is on this one.
    property bool cursor: false
    signal menuRequested(var bubble, real x, real y)
    signal linkRequested(string url)
    signal reactionToggled(string messageId, string emoji, bool add)
    signal reactionPickerRequested(var bubble, Item anchorItem)
    signal downloadRequested(var bubble, var attachment)
    signal viewRequested(var bubble, var attachment)
    // The thread chip of the message was used.
    signal threadRequested(string rootId)
    // The person voted on the poll of the message (the ids of the chosen options) or closed it.
    signal pollVoteRequested(string messageId, var ids)
    signal pollCloseRequested(string messageId)
    // The local translation of this message (an object of `Ai.translationsJson`), or null.
    property var translation: null
    signal translationSourcePicked(string source)
    signal translationHidden
    // The conversation of the pane the message is in.
    property string accountId: App.currentAccountId
    property string convId: App.currentConvId
    property bool linkPreviews: App.currentCapLinkPreviews
    // The jump of a search hit marks the message for a moment.
    property bool highlighted: false
    // Shown from the local cache only (the account is offline); the role is absent in older mocks.
    readonly property bool cached: model.cached === true
    // The line "New" goes above this message (the `firstNew` role; absent in older mocks).
    readonly property bool firstNew: model.firstNew === true
    readonly property bool showDay: sentAtMs > 0 && (!prev || !Util.sameDay(prev.sentAtMs, sentAtMs))
    readonly property bool showSender: !fromMe && (!prev || prev.fromMe || prev.sender !== sender || !Util.sameDay(prev.sentAtMs, sentAtMs))
    readonly property var externals: deleted || !linkPreviews ? [] : Util.externalUrls(text)
    readonly property bool mine: fromMe
    // The roles of the message functions; a model without them (an older mock) shows a plain text.
    // With the setting "show links without tracking" the core cleans the addresses of the text.
    readonly property string html: model.html !== undefined ? Privacy.displayHtml(String(model.html), Privacy.revision) : ""
    readonly property string plain: model.plain !== undefined && model.plain !== "" ? String(model.plain) : text
    readonly property bool edited: model.edited === true
    readonly property bool deleted: model.deleted === true
    readonly property var reply: Util.parseObject(model.replyJson !== undefined ? model.replyJson : "")
    readonly property var reactions: Util.parse(model.reactionsJson !== undefined ? model.reactionsJson : "")
    readonly property var attachments: Util.parse(model.attachmentsJson !== undefined ? model.attachmentsJson : "")
    readonly property string msgId: model ? String(model.id) : ""
    // The part of the text the person selected with the mouse (plain text), "" for none.
    readonly property string selectedPlain: body.selectedText
    // The conversation features of the message (the `convoJson` role; docs/conversations.md).
    readonly property var convo: Util.parseObject(model.convoJson !== undefined ? model.convoJson : "")
    readonly property string threadRootId: convo !== null && convo.threadRoot !== undefined ? String(convo.threadRoot) : msgId
    readonly property var links: Util.linksOf(html)
    // Links that get a "Preview" button (on click only, see LinkPreviewCard). A backend that delivers
    // its own server-side preview (`linkPreviews`) has its placeholder above; these are the others.
    readonly property var previewLinks: deleted || linkPreviews || !settled ? [] : links.slice(0, 3)
    readonly property bool settled: !pending && !failed && !deleted
    readonly property bool canReply: settled && caps.replies === true
    readonly property bool canEdit: settled && mine && caps.edit === true && !(convo && convo.editable === false)
    readonly property bool canDelete: settled && mine && caps.delete === true
    readonly property bool canReact: settled && caps.reactions === true
    readonly property bool canDownload: caps.attachments === true
    readonly property bool canThread: settled && caps.threads === true
    readonly property bool canPin: settled && caps.pins === true
    readonly property bool hasMenu: !deleted || links.length > 0
    readonly property real maxWidth: Math.min(Theme.bubbleMax, root.width - 2 * Theme.s4 - 2 * Theme.s3)
    readonly property real cardWidth: attachments.length > 0 ? Math.min(Theme.px(300), maxWidth) : 0
    readonly property real reactionsWidth: reactions.length > 0 ? Math.min(Theme.px(220), maxWidth) : 0
    readonly property int extWidth: Math.min(320, Theme.bubbleMax, root.width - 2 * Theme.s4 - 2 * Theme.s3)
    readonly property color fg: mine ? Theme.bubbleOwnText : Theme.bubbleOtherText
    readonly property color fgMuted: mine ? Theme.bubbleOwnMuted : Theme.bubbleOtherMuted
    readonly property string statusText: failed ? App.tr("message-failed", App.revision)
        : pending ? App.tr("message-pending", App.revision) : cached ? App.tr("cache-message-cached", App.revision) : ""

    spacing: 2
    Accessible.role: Accessible.StaticText
    Accessible.name: (firstNew ? App.tr("messages-new-divider", App.revision) + ", " : "")
        + (mine ? App.tr("message-from-me", App.revision) : sender) + ", "
        + Util.clockTime(sentAtMs) + ": " + (deleted ? App.tr("message-deleted", App.revision) : plain)
        + (edited ? ", " + App.tr("message-edited", App.revision) : "")
        + attachments.map(a => ", " + a.name).join("")
        + reactions.map(r => ", " + r.emoji + " " + r.count).join("")
        + (statusText !== "" ? ", " + statusText : "")
    Accessible.onPressAction: if (hasMenu) menuRequested(root, bubble.x, bubble.y)

    function attachmentTransfer(id, running) {
        for (let i = transfers.length - 1; i >= 0; i--) {
            const t = transfers[i]
            if (t.direction === "down" && t.messageId === msgId && t.attachmentId === id && (t.state === "running") === running)
                return t
        }
        return null
    }

    DaySeparator {
        visible: root.showDay
        height: visible ? Theme.px(Theme.compact ? 28 : 36) : 0
        width: root.width
        ms: root.sentAtMs
    }
    DaySeparator {
        objectName: "newDivider"
        visible: root.firstNew
        height: visible ? Theme.px(Theme.compact ? 28 : 36) : 0
        width: root.width
        caption: App.tr("messages-new-divider", App.revision)
        accent: true
    }
    Item {
        width: root.width
        height: bubble.height + (root.showSender ? Theme.bubblePad : 0)

        Rectangle {
            id: bubble
            y: root.showSender ? Theme.bubblePad : 0
            x: root.mine ? root.width - width - Theme.s4 : Theme.s4
            width: Math.max(body.width, deletedText.visible ? deletedText.width : 0, meta.implicitWidth, senderText.visible ? senderText.implicitWidth : 0,
                             root.externals.length > 0 ? root.extWidth : 0, root.cardWidth, root.reactionsWidth,
                             quote.visible ? quote.implicitWidth : 0, note.visible ? note.wanted : 0,
                             convoCard.visible ? convoCard.implicitWidth : 0, pollCard.visible ? pollCard.wanted : 0,
                             badge.visible ? badge.width : 0) + 2 * Theme.s3
            height: content.implicitHeight + 2 * Theme.bubblePad + 2
            radius: Theme.radiusL
            color: root.mine ? Theme.bubbleOwn : Theme.bubbleOther
            border.width: root.highlighted || root.cursor ? 3 : root.mine || (Theme.dark && !Theme.highContrast) ? 0 : 1
            border.color: root.highlighted || root.cursor ? Theme.focus : Theme.line
            TapHandler {
                acceptedButtons: Qt.RightButton
                enabled: root.hasMenu
                onTapped: (point) => root.menuRequested(root, point.position.x + bubble.x, point.position.y + bubble.y)
            }
            TapHandler {
                enabled: root.hasMenu
                onLongPressed: root.menuRequested(root, bubble.x, bubble.y)
            }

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
                Rectangle {
                    id: quote
                    visible: root.reply !== null
                    implicitWidth: Math.min(root.maxWidth, Math.max(quoteName.implicitWidth, quoteText.implicitWidth) + 2 * Theme.s2 + 3)
                    implicitHeight: quoteCol.implicitHeight + Theme.s1
                    width: Math.max(implicitWidth, root.cardWidth > 0 ? Math.min(root.cardWidth, root.maxWidth) : 0)
                    height: visible ? implicitHeight : 0
                    radius: Theme.radiusS
                    color: root.mine ? Qt.rgba(1, 1, 1, 0.14) : Theme.hover
                    Accessible.role: Accessible.StaticText
                    Accessible.name: App.trArgs("reply-quote-label", JSON.stringify({ name: root.reply && root.reply.sender ? root.reply.sender : App.tr("reply-quote-unknown", App.revision) }), App.revision)
                        + ": " + (root.reply ? root.reply.preview || "" : "")
                    Rectangle {
                        width: 3
                        height: parent.height
                        radius: 1
                        color: root.mine ? root.fg : Theme.accent
                    }
                    Column {
                        id: quoteCol
                        x: Theme.s2 + 3
                        y: Theme.s1 / 2
                        width: parent.width - x - Theme.s2
                        Txt {
                            id: quoteName
                            width: parent.width
                            text: root.reply && root.reply.sender ? root.reply.sender : App.tr("reply-quote-unknown", App.revision)
                            color: root.fg
                            font.bold: true
                            font.pixelSize: Theme.fontSmall
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                        }
                        Txt {
                            id: quoteText
                            width: parent.width
                            text: root.reply ? root.reply.preview || "" : ""
                            color: root.fgMuted
                            font.pixelSize: Theme.fontSmall
                            maximumLineCount: 2
                            elide: Text.ElideRight
                        }
                    }
                }
                Txt {
                    id: deletedText
                    visible: root.deleted
                    height: visible ? implicitHeight : 0
                    width: Math.min(implicitWidth, root.maxWidth)
                    text: App.tr("message-deleted", App.revision)
                    color: root.fgMuted
                    font.italic: true
                }
                PgpBadge {
                    id: badge
                    pgp: root.model && root.model.pgpJson !== undefined && root.model.pgpJson !== "" ? Util.parseObject(root.model.pgpJson) : null
                    width: Math.min(Theme.px(300), root.maxWidth)
                    fg: root.fg
                    fgMuted: root.fgMuted
                }
                TextEdit {
                    id: body
                    visible: !root.deleted
                    height: visible ? implicitHeight : 0
                    width: Math.min(implicitWidth, root.maxWidth)
                    // The core makes the rich text and allows only a few tags (docs/gui-contract.md);
                    // without it the plain text shows as it is.
                    text: root.html !== "" ? Util.linkColored(Util.paletteReadable(root.html, root.mine ? Theme.bubbleOwn : Theme.bubbleOther), root.mine ? root.fg : Theme.link) : root.text
                    readOnly: true
                    selectByMouse: true
                    wrapMode: TextEdit.Wrap
                    textFormat: root.html !== "" ? TextEdit.RichText : TextEdit.PlainText
                    color: root.fg
                    selectionColor: Theme.accent
                    selectedTextColor: Theme.accentText
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontBody
                    activeFocusOnTab: false
                    Accessible.ignored: true
                    onLinkActivated: link => root.linkRequested(link)
                    HoverHandler {
                        cursorShape: body.hoveredLink !== "" ? Qt.PointingHandCursor : Qt.IBeamCursor
                    }
                }
                TranslationNote {
                    id: note
                    entry: root.deleted ? null : root.translation
                    maxWidth: root.maxWidth
                    fg: root.fg
                    fgMuted: root.fgMuted
                    panelColor: root.mine ? Qt.rgba(1, 1, 1, 0.14) : Theme.hover
                    onSourcePicked: source => root.translationSourcePicked(source)
                    onHideRequested: root.translationHidden()
                }
                Repeater {
                    model: root.deleted ? [] : root.attachments
                    delegate: Loader {
                        id: card
                        required property var modelData
                        width: root.cardWidth
                        // A voice message gets the player, any other file the card.
                        sourceComponent: modelData.voice === true ? voiceCard : fileCard
                        Component {
                            id: fileCard
                            AttachmentCard {
                                attachment: card.modelData
                                accountId: root.accountId
                                convId: root.convId
                                messageId: root.msgId
                                canDownload: root.canDownload
                                busy: root.attachmentTransfer(String(card.modelData.id), true) !== null
                                savedPath: { const t = root.attachmentTransfer(String(card.modelData.id), false); return t && t.state === "done" ? t.path : "" }
                                fg: root.fg
                                fgMuted: root.fgMuted
                                panelColor: root.mine ? Qt.rgba(1, 1, 1, 0.14) : Theme.hover
                                onDownloadRequested: att => root.downloadRequested(root, att)
                                onViewRequested: att => root.viewRequested(root, att)
                            }
                        }
                        Component {
                            id: voiceCard
                            VoiceCard {
                                attachment: card.modelData
                                accountId: root.accountId
                                convId: root.convId
                                messageId: root.msgId
                                canDownload: root.canDownload
                                busy: root.attachmentTransfer(String(card.modelData.id), true) !== null
                                fg: root.fg
                                fgMuted: root.fgMuted
                                panelColor: root.mine ? Qt.rgba(1, 1, 1, 0.14) : Theme.hover
                                onDownloadRequested: att => root.downloadRequested(root, att)
                            }
                        }
                    }
                }
                Repeater {
                    model: root.externals
                    delegate: ExternalContent {
                        required property var modelData
                        width: root.extWidth
                        url: modelData.url
                        accountId: root.accountId
                        convId: root.convId
                        messageId: root.model ? String(root.model.id) : ""
                        unlocked: root.externalUnlocked
                        fg: root.fg
                        fgMuted: root.fgMuted
                        panelColor: root.mine ? Qt.rgba(1, 1, 1, 0.14) : Theme.hover
                    }
                }
                Repeater {
                    model: root.previewLinks
                    delegate: LinkPreviewCard {
                        required property var modelData
                        width: root.extWidth
                        url: modelData
                        fg: root.fg
                        fgMuted: root.fgMuted
                        panelColor: root.mine ? Qt.rgba(1, 1, 1, 0.14) : Theme.hover
                    }
                }
                ReactionBar {
                    visible: root.reactions.length > 0 && !root.deleted
                    width: Math.max(root.reactionsWidth, body.width)
                    reactions: root.reactions
                    canReact: root.canReact
                    fg: root.fg
                    panelColor: root.mine ? Qt.rgba(1, 1, 1, 0.14) : Theme.hover
                    onToggled: (emoji, add) => root.reactionToggled(root.msgId, emoji, add)
                    onAddRequested: item => root.reactionPickerRequested(root, item)
                }
                MessageConvo {
                    id: convoCard
                    convo: root.deleted ? null : root.convo
                    canThread: root.caps.threads === true
                    fg: root.fg
                    panelColor: root.mine ? Qt.rgba(1, 1, 1, 0.14) : Theme.hover
                    onThreadRequested: root.threadRequested(root.threadRootId)
                }
                PollCard {
                    id: pollCard
                    visible: !root.deleted && poll !== null
                    poll: root.convo !== null && root.convo.poll !== undefined ? root.convo.poll : null
                    canVote: root.settled && root.caps.polls === true
                    canClose: root.settled && root.mine && root.caps.polls === true
                    wanted: Math.min(Theme.px(300), root.maxWidth)
                    fg: root.fg
                    fgMuted: root.fgMuted
                    panelColor: root.mine ? Qt.rgba(1, 1, 1, 0.14) : Theme.hover
                    onVoted: ids => root.pollVoteRequested(root.msgId, ids)
                    onCloseRequested: root.pollCloseRequested(root.msgId)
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
                        visible: root.edited && !root.deleted
                        text: App.tr("message-edited", App.revision)
                        color: root.fgMuted
                        font.pixelSize: Theme.fontSmall
                        font.italic: true
                        wrapMode: Text.NoWrap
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
        HoverHandler { id: hover }
        // The mouse way to the menu; the keyboard way is the message cursor of the list.
        IconButton {
            id: menuButton
            visible: root.hasMenu && (hover.hovered || root.cursor || activeFocus)
            focusPolicy: Qt.ClickFocus
            glyph: "dots-three"
            tip: App.tr("message-menu", App.revision)
            x: root.mine ? bubble.x - width - Theme.s1 : bubble.x + bubble.width + Theme.s1
            y: bubble.y
            onClicked: root.menuRequested(root, x, y + height)
        }
    }
}
