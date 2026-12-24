import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQml.Models
import QtQuick.Dialogs
import eu.whinchat.app

// Header, history and composer of a conversation: the selected one (pane 0), or in the
// split view the one of the second pane (pane 1, with its own model and header data).
Rectangle {
    id: root
    property bool narrow: false
    // A pane too small for all the buttons of the header: the rarer ones move into the "more" menu.
    readonly property bool tight: width < Theme.px(560)
    property int pane: 0
    // The split view is on: the panes show which one is worked in, and the second can be closed.
    property bool split: false
    signal backRequested
    signal closeRequested
    signal securityRequested(string accountId, string convId, string subject)
    signal membersRequested(string accountId, string convId)
    // "Show contact" of a message: the contact card of the sender.
    signal contactRequested(string accountId, string name)
    // Reply later and bookmarks (local, see docs/quick-access.md); the window opens the dialogs.
    signal replyLaterRequested(string accountId, string convId, string messageId, string title)
    signal bookmarkRequested(string accountId, string convId, string messageId, string title, string text, string sender, double sentMs)
    signal laterSnoozeRequested(string accountId, string convId, string title)
    // "Open in new window" of the header (docs/windows.md); the main window opens it.
    signal windowRequested(string accountId, string convId)
    // "Reply in thread": the window shows the thread panel (docs/conversations.md).
    signal threadRequested(string accountId, string convId, string rootId)

    // A chat window of its own (ChatWindow.qml): its state (an entry of Windows.stateJson) and its rows.
    property var windowInfo: null
    property var windowModel: null
    readonly property bool second: pane === 1 || windowInfo !== null
    readonly property var info: windowInfo !== null ? windowInfo : (second ? Util.parseObject(App.second) : null)
    readonly property string convKey: second ? (info ? info.key : "") : App.currentKey
    readonly property string accountId: second ? (info ? info.accountId : "") : App.currentAccountId
    readonly property string convId: second ? (info ? info.convId : "") : App.currentConvId
    readonly property string title: second ? (info ? info.title : "") : App.currentTitle
    readonly property string accountName: second ? (info ? info.accountName : "") : App.currentAccountName
    readonly property string accountColor: second ? (info ? info.accountColor : "") : App.currentAccountColor
    readonly property string accountAbbr: second ? (info ? info.accountAbbr : "") : App.currentAccountAbbr
    readonly property string accountState: second ? (info ? info.accountState : "") : App.currentAccountState
    readonly property string level: second ? (info ? info.level : "unknown") : App.currentLevel
    readonly property bool linkPreviews: second ? (info ? info.capLinkPreviews : false) : App.currentCapLinkPreviews
    readonly property bool hasConversation: convKey !== ""
    // The account is not connected: the history comes from the encrypted local cache.
    readonly property bool offline: hasConversation && accountState !== "" && accountState !== "connected"
    // The message a search hit opened is marked for a moment.
    property string highlightId: ""
    readonly property bool worked: split && App.focusedPane === pane
    readonly property var msgModel: windowModel !== null ? windowModel : (second ? SecondMessagesModel : MessagesModel)
    // Counted from the model's own signals: ListView.count does not announce a change that
    // evens out within one event (all rows removed, the new ones inserted).
    property int rows: 0
    // Older history can be loaded by scrolling up, and is being loaded.
    readonly property bool hasOlder: second ? (info ? info.hasOlder === true : false) : App.currentHasOlder
    readonly property bool loadingOlder: second ? (info ? info.loadingOlder === true : false) : App.currentLoadingOlder
    // What the backend of this conversation's account offers, and the files in flight here.
    readonly property var caps: (Util.parseObject(Messaging.capsJson) || {})[accountId] || ({})
    readonly property var transfers: Util.parse(Messaging.transfersJson).filter(t => t.accountId === accountId && t.convId === convId)
    // The call buttons of the header: only where the account can call and the conversation fits
    // (a person: voice and video; a group: only when the account offers group calls).
    readonly property var callRules: Util.parseObject(Calls.rulesJson) || ({})
    readonly property string callKind: hasConversation ? Calls.kindOf(accountId, convId, Calls.revision) : ""
    readonly property bool callsOn: callRules.callsAllowed !== false && !Privacy.locked
        && ((callKind === "direct" && caps.callAudio === true) || (callKind === "group" && caps.callAudio === true && caps.callGroup === true))
    readonly property bool videoCallsOn: callsOn && caps.callVideo === true && callRules.videoAllowed !== false
    readonly property alias messageList: list
    readonly property alias composerItem: composer
    readonly property alias actionMenu: msgMenu
    readonly property alias deleteConfirm: deleteDialog
    readonly property alias linkConfirm: linkDialog
    readonly property alias reactionPicker: picker
    readonly property alias pictureViewer: viewer
    readonly property alias fileGallery: gallery
    readonly property alias pollAsk: pollDialog
    readonly property alias pinnedBar: pinBar
    readonly property alias transferBar: transfersBar
    // The local translations (EXPERIMENTAL, in memory) and whether this conversation translates by itself.
    readonly property var aiTranslations: Util.parseObject(Ai.translationsJson) || ({})
    readonly property bool aiAuto: Ai.allowed && ((Util.parseObject(Ai.stateJson) || {}).translation || {}).enabled === true
        && (((Util.parseObject(Ai.stateJson) || {}).translation || {}).auto || []).indexOf(accountId + "|" + convId) >= 0
    function aiKey(id) {
        return accountId + "\u001f" + convId + "\u001f" + id
    }

    Component.onCompleted: {
        rows = msgModel.rowCount()
        newRow = newIndex()
    }
    Connections {
        target: root.msgModel
        function onRowsInserted() { root.rows = root.msgModel.rowCount(); Qt.callLater(root.tryJump); Qt.callLater(root.updateNew) }
        function onRowsRemoved() { root.rows = root.msgModel.rowCount(); Qt.callLater(root.updateNew) }
        function onModelReset() { root.rows = root.msgModel.rowCount(); Qt.callLater(root.tryJump); Qt.callLater(root.updateNew) }
        function onDataChanged() { Qt.callLater(root.updateNew) }
    }

    // ---- catching up (docs/comfort.md): the line "New" above the first unread message ----
    // The row with the line (the `firstNew` role), -1 for none.
    property int newRow: -1
    // The line sits on the first row while its message is not loaded: the jump loads older ones.
    property bool seekNew: false
    function newIndex() {
        for (let i = lookup.items.count - 1; i >= 0; i--)
            if (lookup.items.get(i).model.firstNew === true)
                return i
        return -1
    }
    function updateNew() {
        newRow = newIndex()
        if (seekNew)
            jumpToNew()
    }
    // Shift+PgUp and the button: the first unread message comes to the top of the view.
    function jumpToNew() {
        const i = newIndex()
        newRow = i
        seekNew = i === 0 && hasOlder
        if (i < 0)
            return false
        list.cursor = -1
        list.follow = false
        list.positionViewAtIndex(i, ListView.Beginning)
        if (seekNew)
            requestOlder()
        return true
    }
    // The line is above the shown part of the history: the button offers the jump.
    readonly property bool newAbove: {
        list.contentY
        list.contentHeight
        list.height
        if (newRow < 0 || !list.visible)
            return false
        const item = list.itemAtIndex(newRow)
        if (item)
            return item.y < list.contentY
        const mid = list.indexAt(list.width / 2, list.contentY + list.height / 2)
        return mid < 0 || mid > newRow
    }

    // Scrolls to the message of a search hit (pane 0) once its row is in the model; the
    // rows of an older conversation arrive after the jump was asked for.
    function tryJump() {
        const id = App.jumpMessage
        if (second || id === "" || !hasConversation)
            return
        for (let i = 0; i < lookup.items.count; i++) {
            if (lookup.items.get(i).model.id === id) {
                highlightId = id
                list.follow = false
                list.positionViewAtIndex(i, ListView.Center)
                highlightTimer.restart()
                App.clearJump()
                return
            }
        }
    }
    Connections {
        target: App
        function onJumpMessageChanged() { Qt.callLater(root.tryJump) }
    }
    Timer {
        id: highlightTimer
        interval: 2500
        onTriggered: root.highlightId = ""
    }
    // Reaching the top (or a list too short to scroll) loads the next older chunk.
    function requestOlder() {
        if (hasOlder && !loadingOlder && hasConversation && (list.atYBeginning || list.contentHeight < list.height))
            App.loadOlder(accountId, convId)
    }
    onHasOlderChanged: Qt.callLater(requestOlder)
    onLoadingOlderChanged: if (!loadingOlder) Qt.callLater(requestOlder)

    // Pinned messages and threads, where the account offers them (docs/conversations.md).
    readonly property bool canPin: caps.pins === true
    onCanPinChanged: loadPins()
    // The account and the conversation id change one after the other: each one asks, and the
    // request is made once both are there.
    onAccountIdChanged: loadPins()
    onConvIdChanged: loadPins()
    // A picture or file list belongs to the conversation it was opened in.
    onConvKeyChanged: {
        loadPins()
        viewer.close()
        gallery.close()
    }
    function loadPins() {
        if (hasConversation && canPin && accountId !== "" && convId !== "")
            Convo.pinsLoad(accountId, convId)
    }
    function isPinned(id) {
        return ((Util.parseObject(Convo.pinnedJson) || {})[accountId + "|" + convId] || []).some(p => p.id === id)
    }

    function focusInput() {
        composer.focusInput()
    }
    function focusMessages() {
        if (list.visible)
            list.forceActiveFocus()
        else
            composer.focusInput()
    }
    // ---- the functions of a message (the menu, the keys, the bubble's buttons) ----
    function replyTo(b) {
        composer.startReply({ id: b.msgId, sender: b.mine ? App.tr("message-from-me", App.revision) : b.sender,
                              preview: Util.shortText(b.plain, 120) })
    }
    function editMessage(b) {
        const e = Util.parseObject(Messaging.textForEdit(accountId, convId, b.msgId))
        if (e)
            composer.startEdit(b.msgId, e.text, e.picked || [])
    }
    // "Quote": the selected part of the message, or all of it, as a quoted block in the composer.
    // The answer (`replyTo`) stays as it is; every backend can take it (it is plain text).
    function quoteMessage(b, selected) {
        if (b && !b.deleted)
            composer.insertQuote(selected !== undefined && String(selected).trim() !== "" ? selected : b.plain)
    }
    // The person's last message of this conversation that can be edited, as a model row, or null.
    // Up in the empty composer starts the edit of it. `caps.editWindowMs` (0 or absent: no limit)
    // is the age a message may have at most.
    function lastEditable() {
        if (caps.edit !== true)
            return null
        const limit = Number(caps.editWindowMs || 0)
        for (let i = lookup.items.count - 1; i >= 0; i--) {
            const m = lookup.items.get(i).model
            if (!m.fromMe)
                continue
            if (m.deleted)
                continue
            // A poll, a voice message or a bare attachment has no text to edit.
            const cv = Util.parseObject(m.convoJson !== undefined ? m.convoJson : "")
            if (cv && cv.editable === false)
                continue
            if (m.pending || m.failed)
                return null
            if (limit > 0 && Date.now() - Number(m.sentAtMs) > limit)
                return null
            const e = Util.parseObject(Messaging.textForEdit(accountId, convId, String(m.id)))
            return e ? { id: String(m.id), text: e.text, picked: e.picked || [] } : null
        }
        return null
    }
    function editLast() {
        const m = lastEditable()
        if (m)
            composer.startEdit(m.id, m.text, m.picked)
    }
    function replyLater(b) {
        replyLaterRequested(accountId, convId, b ? b.msgId : "", title)
    }
    function bookmark(b) {
        bookmarkRequested(accountId, convId, b ? b.msgId : "", title, b ? b.plain : "", b ? (b.mine ? App.tr("message-from-me", App.revision) : b.sender) : "", b ? b.sentAtMs : 0)
    }
    function askDelete(b) {
        deleteDialog.messageId = b.msgId
        deleteDialog.open()
    }
    function copyText(b) {
        clip.text = b.plain
        clip.selectAll()
        clip.copy()
    }
    function react(b, emoji) {
        const have = b.reactions.some(r => r.emoji === emoji && r.mine)
        Messaging.react(accountId, convId, b.msgId, emoji, !have)
    }
    function download(b, att) {
        folderDialog.bubble = b
        folderDialog.attachment = att
        folderDialog.open()
    }
    // ---- pictures and files of the conversation (MediaViewer.qml, MediaGallery.qml)
    // The pictures of the shown history, oldest first, for the viewer's next and previous.
    function pictures() {
        const out = []
        const all = Util.parse(Media.filesJson(accountId, convId))
        for (let i = all.length - 1; i >= 0; i--)
            if (all[i].kind === "image")
                out.push(all[i])
        return out
    }
    // Opens the viewer on a picture; with no id (the screenshot hook) on the newest one.
    function viewPicture(messageId, attachmentId) {
        const list = pictures()
        const at = messageId === "" ? list.length - 1
            : list.findIndex(f => String(f.messageId) === String(messageId) && String(f.attachmentId) === String(attachmentId))
        if (at >= 0)
            viewer.show(list, at)
    }
    function saveFile(messageId, attachmentId) {
        folderDialog.bubble = { msgId: String(messageId) }
        folderDialog.attachment = { id: String(attachmentId) }
        folderDialog.open()
    }
    // Scrolls to a message of the shown history (the gallery's "show in conversation"); false
    // when it is not loaded here.
    function jumpToMessage(id) {
        for (let i = 0; i < lookup.items.count; i++) {
            if (String(lookup.items.get(i).model.id) === String(id)) {
                highlightId = id
                list.follow = false
                list.positionViewAtIndex(i, ListView.Center)
                highlightTimer.restart()
                return true
            }
        }
        return false
    }
    // A pinned message: shown here when it is loaded. Else only the first pane of the main
    // window may ask the core to open it (App.openMessage selects there); a second pane or a
    // chat window keeps its own place.
    function jumpToPin(id) {
        if (jumpToMessage(id))
            return
        if (pane === 0 && windowInfo === null)
            App.openMessage(accountId, convId, id)
    }
    function openGallery() {
        gallery.show()
    }
    // A dialog or popup of this view is open: the shortcuts of the window rest.
    readonly property bool dialogOpen: viewer.visible || gallery.visible || pollDialog.visible || picker.visible
        || msgMenu.visible || deleteDialog.visible || linkDialog.visible || sendLater.visible || plannedList.visible
        || composer.recorderItem.dialog.visible
    // The panic lock: no picture, file list, poll text, menu or consent text stays on the screen
    // (and none comes back when the lock opens).
    function closeMedia() {
        viewer.close()
        gallery.close()
        composer.recorderItem.dialog.close()
        pollDialog.close()
        picker.close()
        msgMenu.close()
        deleteDialog.close()
        linkDialog.close()
        sendLater.close()
        plannedList.close()
    }
    function openMenu(b, x, y) {
        // The selection is read now: the menu takes the focus, and a selection does not outlast it.
        msgMenu.selected = b ? b.selectedPlain : ""
        msgMenu.bubble = b
        msgMenu.popup(b, x, y)
    }
    function menuAtCursor() {
        const b = list.itemAtIndex(list.cursor)
        if (b)
            openMenu(b, b.width / 2, Theme.s4)
    }
    // The row above `i`, for the day separator and the sender name.
    function previous(i) {
        return i > 0 && i <= lookup.items.count ? lookup.items.get(i - 1).model : null
    }

    color: Theme.canvas
    onHasConversationChanged: if (hasConversation && !narrow && (!split || worked)) focusInput()

    TextEdit { id: clip; visible: false }
    // The header buttons that do not fit a small pane.
    AppMenu {
        id: moreMenu
        objectName: "headerMoreMenu"
        MenuItem {
            text: App.tr("later-header", App.revision)
            onTriggered: root.replyLater(null)
        }
        MenuItem {
            text: App.tr("gallery-button", App.revision)
            onTriggered: root.openGallery()
        }
        MenuItem {
            text: App.tr("bookmark-header", App.revision)
            onTriggered: root.bookmark(null)
        }
        MenuItem {
            visible: root.windowInfo === null
            height: visible ? implicitHeight : 0
            text: App.tr("window-open", App.revision)
            onTriggered: root.windowRequested(root.accountId, root.convId)
        }
        MenuItem {
            visible: root.videoCallsOn
            height: visible ? implicitHeight : 0
            text: App.tr("call-start-video", App.revision)
            onTriggered: Calls.start(root.accountId, root.convId, "video")
        }
    }
    AppMenu {
        id: msgMenu
        property var bubble: null
        property string selected: ""
        readonly property var b: bubble
        background: Rectangle {
            implicitWidth: Theme.px(220)
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
        }
        onClosed: if (!deleteDialog.visible && !folderDialog.visible) list.forceActiveFocus()
        MenuItem {
            visible: msgMenu.b && msgMenu.b.canReply
            height: visible ? implicitHeight : 0
            text: App.tr("message-reply", App.revision)
            onTriggered: root.replyTo(msgMenu.b)
        }
        MenuItem {
            objectName: "quoteItem"
            visible: msgMenu.b && !msgMenu.b.deleted && composer.usable
            height: visible ? implicitHeight : 0
            text: App.tr(msgMenu.selected !== "" ? "message-quote-selection" : "message-quote", App.revision)
            onTriggered: root.quoteMessage(msgMenu.b, msgMenu.selected)
        }
        MenuItem {
            objectName: "threadItem"
            visible: msgMenu.b && msgMenu.b.canThread
            height: visible ? implicitHeight : 0
            text: App.tr("thread-reply", App.revision)
            onTriggered: root.threadRequested(root.accountId, root.convId, msgMenu.b.threadRootId)
        }
        MenuItem {
            objectName: "pinItem"
            visible: msgMenu.b && msgMenu.b.canPin
            height: visible ? implicitHeight : 0
            text: App.tr(root.isPinned(msgMenu.b ? msgMenu.b.msgId : "") ? "message-unpin" : "message-pin", App.revision)
            onTriggered: root.isPinned(msgMenu.b.msgId) ? Convo.unpin(root.accountId, root.convId, msgMenu.b.msgId)
                                                        : Convo.pin(root.accountId, root.convId, msgMenu.b.msgId)
        }
        MenuItem {
            visible: msgMenu.b && msgMenu.b.canEdit
            height: visible ? implicitHeight : 0
            text: App.tr("message-edit", App.revision)
            onTriggered: root.editMessage(msgMenu.b)
        }
        MenuItem {
            visible: msgMenu.b && msgMenu.b.canReact
            height: visible ? implicitHeight : 0
            text: App.tr("message-react", App.revision)
            onTriggered: root.askReaction(msgMenu.b, msgMenu.b)
        }
        MenuItem {
            objectName: "translateItem"
            visible: msgMenu.b && !msgMenu.b.deleted && Ai.allowed && ((Util.parseObject(Ai.stateJson) || {}).translation || {}).enabled === true
            height: visible ? implicitHeight : 0
            text: App.tr("ai-translate-action", App.revision)
            onTriggered: Ai.translate(root.accountId, root.convId, msgMenu.b.msgId, "", false)
        }
        MenuItem {
            visible: msgMenu.b && !msgMenu.b.deleted
            height: visible ? implicitHeight : 0
            text: App.tr("message-copy", App.revision)
            onTriggered: root.copyText(msgMenu.b)
        }
        MenuItem {
            visible: msgMenu.b && !msgMenu.b.mine && msgMenu.b.sender !== ""
            height: visible ? implicitHeight : 0
            text: App.tr("message-show-contact", App.revision)
            onTriggered: root.contactRequested(root.accountId, msgMenu.b.sender)
        }
        MenuItem {
            visible: msgMenu.b && !msgMenu.b.deleted
            height: visible ? implicitHeight : 0
            text: App.tr("message-reply-later", App.revision)
            onTriggered: root.replyLater(msgMenu.b)
        }
        MenuItem {
            visible: msgMenu.b && !msgMenu.b.deleted
            height: visible ? implicitHeight : 0
            text: App.tr("message-bookmark", App.revision)
            onTriggered: root.bookmark(msgMenu.b)
        }
        Repeater {
            model: msgMenu.b && msgMenu.b.canDownload && !msgMenu.b.deleted ? msgMenu.b.attachments : []
            delegate: MenuItem {
                id: saveEntry
                required property var modelData
                text: App.trArgs("attach-download", JSON.stringify({ name: modelData.name }), App.revision)
                // The sender chose the name: the entry's own label reads markup (an `<img>` loads
                // from its server, and ends the program on Qt 6.12).
                contentItem: Txt {
                    text: saveEntry.text
                    elide: Text.ElideMiddle
                    wrapMode: Text.NoWrap
                    verticalAlignment: Text.AlignVCenter
                }
                onTriggered: root.download(msgMenu.b, modelData)
            }
        }
        Repeater {
            model: msgMenu.b ? msgMenu.b.links : []
            delegate: MenuItem {
                required property string modelData
                text: App.trArgs("message-open-link", JSON.stringify({ host: Util.hostOf(modelData) }), App.revision)
                onTriggered: root.askLink(modelData)
            }
        }
        Repeater {
            model: msgMenu.b ? msgMenu.b.links : []
            delegate: MenuItem {
                required property string modelData
                text: App.trArgs("message-copy-link", JSON.stringify({ host: Util.hostOf(modelData) }), App.revision)
                onTriggered: root.copyLink(modelData)
            }
        }
        MenuItem {
            visible: msgMenu.b && msgMenu.b.canDelete
            height: visible ? implicitHeight : 0
            text: App.tr("message-delete", App.revision)
            onTriggered: root.askDelete(msgMenu.b)
        }
    }
    function askReaction(b, anchorItem) {
        picker.bubble = b
        picker.openFor(anchorItem)
    }
    // The address a link really goes to: without the tracking parameters when that is chosen.
    function cleaned(url) {
        return Util.parseObject(Privacy.cleanLink(url)) || { url: url, changed: false }
    }
    function askLink(url) {
        const c = cleaned(url)
        linkDialog.url = c.url
        linkDialog.trackingRemoved = c.changed === true
        linkDialog.open()
    }
    function copyLink(url) {
        clip.text = cleaned(url).url
        clip.selectAll()
        clip.copy()
    }
    EmojiPicker {
        id: picker
        property var bubble: null
        allowed: root.caps.reactionSet || []
        onPicked: emoji => root.react(bubble, emoji)
        onClosed: list.forceActiveFocus()
    }
    ConfirmDialog {
        id: deleteDialog
        property string messageId
        title: App.tr("message-delete-title", App.revision)
        message: App.tr("message-delete-body", App.revision)
        confirmText: App.tr("message-delete-confirm", App.revision)
        danger: true
        onConfirmed: Messaging.deleteMessage(root.accountId, root.convId, messageId)
        onClosed: list.forceActiveFocus()
    }
    // A link of a message opens only after the person saw where it goes.
    ConfirmDialog {
        id: linkDialog
        property string url
        property bool trackingRemoved: false
        title: App.tr("link-open-title", App.revision)
        message: App.tr("link-open-body", App.revision) + "\n\n" + url
            + (trackingRemoved ? "\n\n" + App.tr("link-tracking-removed", App.revision) : "")
        confirmText: App.tr("link-open-confirm", App.revision)
        onConfirmed: Qt.openUrlExternally(url)
    }
    // Where a file is saved: a folder; the file keeps its name and replaces nothing there.
    FolderDialog {
        id: folderDialog
        property var bubble: null
        property var attachment: null
        title: App.tr("attach-save-title", App.revision)
        onAccepted: if (bubble && attachment)
            Messaging.downloadAttachment(root.accountId, root.convId, bubble.msgId, String(attachment.id), String(selectedFolder))
    }
    MediaViewer {
        id: viewer
        accountId: root.accountId
        convId: root.convId
        onSaveRequested: item => root.saveFile(item.messageId, item.attachmentId)
    }
    MediaGallery {
        id: gallery
        accountId: root.accountId
        convId: root.convId
        onImageRequested: (messageId, attachmentId) => root.viewPicture(messageId, attachmentId)
        onSaveRequested: (messageId, attachmentId) => root.saveFile(messageId, attachmentId)
        onJumpRequested: messageId => Qt.callLater(root.jumpToMessage, messageId)
    }
    SendLaterDialog {
        id: sendLater
        onScheduled: composer.scheduledNow()
    }
    ScheduledList {
        id: plannedList
    }
    FileDialog {
        id: fileDialog
        fileMode: FileDialog.OpenFile
        title: App.tr("attach-choose-title", App.revision)
        onAccepted: Messaging.sendFile(root.accountId, root.convId, String(selectedFile))
    }
    function chooseFile() {
        fileDialog.open()
    }

    // Reads rows of MessagesModel by index; the view itself uses the model directly.
    DelegateModel {
        id: lookup
        model: root.msgModel
        delegate: Item {}
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        Rectangle {
            Layout.fillWidth: true
            implicitHeight: Theme.px(Theme.compact ? 56 : 68)
            color: Theme.panel
            // The pane that is worked in carries a bar in the accent colour (and the text of its name).
            Rectangle {
                visible: root.worked
                width: parent.width
                height: Theme.px(3)
                color: Theme.accent
            }
            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: Theme.s3
                anchors.rightMargin: Theme.s4
                spacing: Theme.s2
                IconButton {
                    visible: root.narrow && !root.second
                    glyph: "caret-left"
                    tip: App.tr("messages-back", App.revision)
                    onClicked: root.backRequested()
                }
                ColumnLayout {
                    visible: root.hasConversation
                    spacing: 0
                    Layout.fillWidth: true
                    Layout.leftMargin: root.narrow ? 0 : Theme.s2
                    Txt {
                        text: root.title
                        font.bold: true
                        font.pixelSize: Theme.fontLarge
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                        Accessible.role: Accessible.Heading
                    }
                    RowLayout {
                        spacing: Theme.s2
                        Layout.fillWidth: true
                        AccountDot {
                            accountColor: root.accountColor
                            abbr: root.accountAbbr
                            label: root.accountName
                            size: Theme.px(12)
                        }
                        Txt {
                            text: root.accountName + (root.accountState !== "connected"
                                ? " · " + App.tr("account-state-" + root.accountState, App.revision) : "")
                            color: Theme.muted
                            font.pixelSize: Theme.fontSmall
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                        }
                    }
                }
                AiConversationButton {
                    visible: root.hasConversation && (translationOn || summaryOn)
                    accountId: root.accountId
                    convId: root.convId
                }
                IconButton {
                    objectName: "callAudioButton"
                    visible: root.callsOn
                    glyph: "phone"
                    tip: App.tr("call-start-audio", App.revision)
                    onClicked: Calls.start(root.accountId, root.convId, "audio")
                }
                IconButton {
                    objectName: "callVideoButton"
                    // A small pane has it in the menu "More actions": the title keeps its room.
                    visible: root.videoCallsOn && !root.tight
                    glyph: "video-camera"
                    tip: App.tr("call-start-video", App.revision)
                    onClicked: Calls.start(root.accountId, root.convId, "video")
                }
                IconButton {
                    visible: root.hasConversation && !root.tight
                    glyph: "clock"
                    tip: App.tr("later-header", App.revision)
                    iconColor: laterBar.marked ? Theme.link : Theme.text
                    onClicked: root.replyLater(null)
                }
                IconButton {
                    objectName: "galleryButton"
                    visible: root.hasConversation && !root.tight
                    glyph: "images"
                    tip: App.tr("gallery-button", App.revision)
                    onClicked: root.openGallery()
                }
                IconButton {
                    visible: root.hasConversation && !root.tight
                    glyph: "bookmark-simple"
                    tip: App.tr("bookmark-header", App.revision)
                    onClicked: root.bookmark(null)
                }
                IconButton {
                    // Backends that can verify keys list the people with the state of their keys.
                    visible: root.hasConversation && root.caps.verification === true
                    glyph: "users-three"
                    tip: App.tr("members-button", App.revision)
                    onClicked: root.membersRequested(root.accountId, root.convId)
                }
                // The words of the level (long in German and French) show only when the title keeps room.
                TextMetrics {
                    id: levelWords
                    text: App.tr("level-" + root.level, App.revision)
                    font.bold: true
                    font.pixelSize: Theme.fontSmall
                }
                SecurityIcon {
                    objectName: "headerSecurity"
                    visible: root.hasConversation
                    level: root.level
                    showLabel: !root.narrow && root.width >= Theme.px(520) + levelWords.width
                    onClicked: root.securityRequested(root.accountId, root.convId, root.title)
                }
                IconButton {
                    visible: root.hasConversation && root.windowInfo === null && !root.tight
                    glyph: "arrow-square-out"
                    tip: App.tr("window-open", App.revision)
                    onClicked: root.windowRequested(root.accountId, root.convId)
                }
                IconButton {
                    id: moreButton
                    objectName: "headerMore"
                    visible: root.hasConversation && root.tight
                    glyph: "dots-three"
                    tip: App.tr("header-more", App.revision)
                    onClicked: moreMenu.popup(moreButton, 0, moreButton.height)
                }
                IconButton {
                    visible: root.second
                    glyph: "x"
                    tip: App.tr(root.windowInfo !== null ? "window-close" : "view-split-close", App.revision)
                    onClicked: root.closeRequested()
                }
                Item {
                    visible: !root.hasConversation
                    Layout.fillWidth: true
                }
                BusyIndicator {
                    running: App.busy && !root.second && !Theme.reducedMotion
                    visible: App.busy && !root.second
                    implicitWidth: Theme.px(24)
                    implicitHeight: Theme.px(24)
                    palette.dark: Theme.accent
                    Accessible.name: App.tr("busy-label", App.revision)
                }
            }
            Rectangle {
                anchors.bottom: parent.bottom
                width: parent.width
                height: 1
                color: Theme.line
            }
        }
        ReplyLaterBar {
            id: laterBar
            Layout.fillWidth: true
            accountId: root.hasConversation ? root.accountId : ""
            convId: root.convId
            title: root.title
            onSnoozeRequested: (account, conv, name) => root.laterSnoozeRequested(account, conv, name)
        }
        PinnedBar {
            id: pinBar
            Layout.fillWidth: true
            accountId: root.hasConversation ? root.accountId : ""
            convId: root.convId
            canPin: root.canPin
            onJumpRequested: id => root.jumpToPin(id)
            onUnpinRequested: id => Convo.unpin(root.accountId, root.convId, id)
        }
        ConnectionBanner {
            Layout.fillWidth: true
        }
        // Reading from the cache while the account of this conversation is not connected.
        Rectangle {
            visible: root.offline
            Layout.fillWidth: true
            implicitHeight: visible ? Math.max(Theme.control - Theme.s2, cacheRow.implicitHeight + Theme.s3) : 0
            color: Theme.warnBg
            Accessible.role: Accessible.AlertMessage
            Accessible.name: cacheNote.text
            RowLayout {
                id: cacheRow
                anchors.fill: parent
                anchors.leftMargin: Theme.s4
                anchors.rightMargin: Theme.s4
                spacing: Theme.s2
                Icon {
                    name: "wifi-slash"
                    color: Theme.warn
                    size: Theme.px(18)
                }
                Txt {
                    id: cacheNote
                    text: App.tr("cache-offline-banner", App.revision)
                    color: Theme.warn
                    Layout.fillWidth: true
                }
            }
        }
        Item {
            Layout.fillWidth: true
            Layout.fillHeight: true

            ListView {
                id: list
                property bool follow: true

                anchors.fill: parent
                visible: root.hasConversation && root.rows > 0
                clip: true
                activeFocusOnTab: true
                model: root.msgModel
                spacing: Theme.messageGap
                topMargin: Theme.s3
                bottomMargin: Theme.s3
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: AppScrollBar {}
                Accessible.role: Accessible.List
                Accessible.name: root.title
                // The keys scroll when the list has the focus (F6, Tab).
                Keys.onUpPressed: event => {
                    if (event.modifiers & Qt.ControlModifier) moveCursor(-1)
                    else contentY = Math.max(originY - topMargin, contentY - Theme.px(60))
                }
                Keys.onDownPressed: event => {
                    if (event.modifiers & Qt.ControlModifier) moveCursor(1)
                    else contentY = Math.min(originY + contentHeight + bottomMargin - height, contentY + Theme.px(60))
                }
                // The message cursor: Ctrl+Up and Ctrl+Down choose a message, then Enter or the menu key
                // opens its menu, R replies, E edits, Delete deletes, Escape leaves it.
                property int cursor: -1
                function moveCursor(step) {
                    if (count === 0)
                        return
                    const next = cursor < 0 ? (step < 0 ? count - 1 : -1) : cursor + step
                    cursor = next < 0 || next >= count ? -1 : next
                    if (cursor >= 0) {
                        follow = false
                        positionViewAtIndex(cursor, ListView.Contain)
                    } else {
                        follow = true
                        toEnd()
                    }
                }
                function cursorBubble() {
                    return cursor >= 0 ? itemAtIndex(cursor) : null
                }
                Keys.onPressed: event => {
                    const ctrl = (event.modifiers & Qt.ControlModifier) !== 0
                    const b = cursorBubble()
                    if (b && (event.key === Qt.Key_Return || event.key === Qt.Key_Enter || event.key === Qt.Key_Menu
                                   || (event.key === Qt.Key_F10 && (event.modifiers & Qt.ShiftModifier)))) { root.menuAtCursor(); event.accepted = true }
                    else if (b && event.key === Qt.Key_Escape) { cursor = -1; event.accepted = true }
                    else if (b && event.key === Qt.Key_R && b.canReply) { root.replyTo(b); composer.focusInput(); event.accepted = true }
                    else if (b && event.key === Qt.Key_Q && !b.deleted && !ctrl) { root.quoteMessage(b, b.selectedPlain); composer.focusInput(); event.accepted = true }
                    else if (b && event.key === Qt.Key_E && b.canEdit) { root.editMessage(b); composer.focusInput(); event.accepted = true }
                    else if (b && event.key === Qt.Key_L && !b.deleted && !ctrl) { root.replyLater(b); event.accepted = true }
                    else if (b && event.key === Qt.Key_B && !b.deleted && !ctrl) { root.bookmark(b); event.accepted = true }
                    else if (b && event.key === Qt.Key_Delete && b.canDelete) { root.askDelete(b); event.accepted = true }
                    else if (event.key === Qt.Key_PageUp) { contentY = Math.max(originY - topMargin, contentY - height * 0.9); event.accepted = true }
                    else if (event.key === Qt.Key_PageDown) { contentY = Math.min(originY + contentHeight + bottomMargin - height, contentY + height * 0.9); event.accepted = true }
                    else if (event.key === Qt.Key_Home) { contentY = originY - topMargin; event.accepted = true }
                    else if (event.key === Qt.Key_End) { follow = true; toEnd(); event.accepted = true }
                }
                // A visible ring while the list is the focus.
                Rectangle {
                    anchors.fill: parent
                    visible: list.activeFocus
                    color: "transparent"
                    border.width: 2
                    border.color: Theme.focus
                    radius: Theme.radiusS
                }

                // Older messages arrive above the first row: the row the person looks at stays where it is.
                property int keepIndex: -1
                property real keepOffset: 0
                Connections {
                    target: root.msgModel
                    function onRowsAboutToBeInserted(parent, first, last) {
                        if (first !== 0 || list.count === 0 || list.follow)
                            return
                        const i = list.indexAt(list.width / 2, list.contentY + 1)
                        const item = list.itemAtIndex(i)
                        list.keepIndex = item ? i : -1
                        list.keepOffset = item ? list.contentY - item.y : 0
                    }
                    function onRowsInserted(parent, first, last) {
                        if (first !== 0 || list.keepIndex < 0)
                            return
                        const i = list.keepIndex + (last - first + 1)
                        const offset = list.keepOffset
                        list.keepIndex = -1
                        list.positionViewAtIndex(i, ListView.Beginning)
                        list.contentY += offset
                    }
                }
                onAtYBeginningChanged: if (atYBeginning) root.requestOlder()

                // Stick to the newest message unless the user scrolled up. A pixel or two short of
                // the end counts as the end: the height of new rows is estimated and moves it a little.
                onContentYChanged: follow = atYEnd || originY + contentHeight + bottomMargin - height - contentY < 2
                onContentHeightChanged: if (follow) Qt.callLater(toEnd)
                onHeightChanged: if (follow) Qt.callLater(toEnd)
                onCountChanged: if (follow) Qt.callLater(toEnd)
                // positionViewAtEnd stops short of bottomMargin, where atYEnd (and so follow) is still false.
                function toEnd() {
                    if (root.highlightId !== "")
                        return   // a search hit was opened: stay on it
                    positionViewAtEnd()
                    contentY = Math.max(originY - topMargin, originY + contentHeight + bottomMargin - height)
                }
                Connections {
                    target: root
                    function onConvKeyChanged() {
                        root.seekNew = false
                        list.cursor = -1
                        list.follow = true
                        Qt.callLater(list.toEnd)
                    }
                }
                delegate: MessageBubble {
                    required property int index
                    width: ListView.view.width
                    prev: root.previous(index)
                    accountId: root.accountId
                    convId: root.convId
                    linkPreviews: root.linkPreviews
                    highlighted: root.highlightId !== "" && model.id === root.highlightId
                    caps: root.caps
                    transfers: root.transfers
                    cursor: ListView.view.cursor === index
                    translation: root.aiTranslations[root.aiKey(model.id)] || null
                    Component.onCompleted: if (root.aiAuto && !fromMe && !deleted && translation === null)
                        Ai.translate(root.accountId, root.convId, String(model.id), "", true)
                    onTranslationSourcePicked: source => Ai.translate(root.accountId, root.convId, msgId, source, false)
                    onTranslationHidden: Ai.clearTranslation(root.aiKey(model.id))
                    onMenuRequested: (b, x, y) => root.openMenu(b, x, y)
                    onThreadRequested: rootId => root.threadRequested(root.accountId, root.convId, rootId)
                    onPollVoteRequested: (id, ids) => Convo.pollVote(root.accountId, root.convId, id, JSON.stringify(ids))
                    onPollCloseRequested: id => Convo.pollClose(root.accountId, root.convId, id)
                    onLinkRequested: url => root.askLink(url)
                    onReactionToggled: (id, emoji, add) => Messaging.react(root.accountId, root.convId, id, emoji, add)
                    onReactionPickerRequested: (b, item) => root.askReaction(b, item)
                    onDownloadRequested: (b, att) => root.download(b, att)
                    onViewRequested: (b, att) => root.viewPicture(b.msgId, att.id)
                }
            }
            // Shown while older messages come in.
            Rectangle {
                visible: root.loadingOlder
                anchors.top: parent.top
                anchors.horizontalCenter: parent.horizontalCenter
                anchors.topMargin: Theme.s2
                z: 2
                radius: height / 2
                color: Theme.card
                border.width: 1
                border.color: Theme.line
                width: olderText.implicitWidth + 2 * Theme.s3
                height: olderText.implicitHeight + Theme.s2
                Accessible.role: Accessible.StaticText
                Accessible.name: olderText.text
                Txt {
                    id: olderText
                    anchors.centerIn: parent
                    text: App.tr("messages-loading-older", App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.NoWrap
                }
            }
            // The line "New" is above the shown part: one click (or Tab and Enter) jumps to it.
            AppButton {
                id: jumpNew
                objectName: "jumpNewButton"
                visible: root.newAbove && !root.loadingOlder
                anchors.top: parent.top
                anchors.horizontalCenter: parent.horizontalCenter
                anchors.topMargin: Theme.s2
                z: 2
                kind: "primary"
                text: App.tr("messages-jump-new", App.revision)
                onClicked: root.jumpToNew()
            }
            EmptyState {
                anchors.centerIn: parent
                width: Math.min(parent.width - 2 * Theme.s5, 360)
                visible: !list.visible
                bird: !root.hasConversation
                glyph: "chat-circle-dots"
                title: App.tr(root.hasConversation ? "messages-empty" : "messages-select", App.revision)
                hint: App.tr(root.hasConversation ? "messages-empty-hint" : "messages-select-hint", App.revision)
            }
        }
        TransferBar {
            id: transfersBar
            Layout.fillWidth: true
            visible: root.hasConversation && shown.length > 0
            transfers: root.transfers
        }
        PollDialog { id: pollDialog }
        MlsBar {
            Layout.fillWidth: true
            accountId: root.accountId
            convId: root.convId
        }
        Composer {
            id: composer
            Layout.fillWidth: true
            caps: root.caps
            transfers: root.transfers
            onAttachRequested: root.chooseFile()
            onPollRequested: pollDialog.ask(root.accountId, root.convId)
            onSendLaterRequested: (text, pickedJson, replyId) => sendLater.startFor(root.accountId, root.convId, text, pickedJson, replyId,
                root.caps.attachments === true && root.caps.maxAttachmentBytes > 0, Number(root.caps.maxAttachmentBytes || 0))
            onScheduledListRequested: plannedList.open()
            onEditLastRequested: root.editLast()
            visible: root.hasConversation
            active: root.hasConversation
            offline: root.offline
            accountId: root.accountId
            convId: root.convId
            accountName: root.accountName
            accountColor: root.accountColor
            accountAbbr: root.accountAbbr
            processState: root.second ? (root.info ? root.info.processState : "") : App.currentProcessState
            processText: root.second ? (root.info ? root.info.processText : "") : App.currentProcessText
        }
    }
}
