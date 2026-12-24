import QtQuick
import QtQuick.Controls.Basic
import QtQml.Models
import eu.whinchat.app

// The shared list of the selected area, filtered by `filter` (title, preview, account
// label); emits `chosen(accountId, convId)` on click or Enter.
Item {
    id: root
    property string filter: ""
    signal chosen(string accountId, string convId)
    signal splitRequested(string accountId, string convId)
    signal windowRequested(string accountId, string convId)
    // "Reply later" from the context menu; the window opens the dialog.
    signal laterRequested(string accountId, string convId, string title)
    // "Mark all as read" of the account of a row; the window asks first.
    signal markAllReadRequested(string accountId, string name)
    // The conversations marked "reply later": {conversationKey: "set" | "due"}.
    readonly property var laterMarks: Util.parseObject(Quick.marksJson) || ({})
    // The conversations with a draft: {conversationKey: true}.
    readonly property var draftMarks: Util.parseObject(Messaging.draftKeysJson) || ({})

    // The rows that pass the filter, in list order (key, accountId, convId, unread, muted), built
    // when a key needs them (`shownRows()`), not on every change of the model: reading thousands
    // of rows back from the model takes long.
    property var shownCache: []
    property bool shownDirty: true
    // The last filter pass had a filter: clearing it must put every row back.
    property bool filtered: false
    // The conversation in the second pane of the split view, if any.
    readonly property string secondKey: {
        const o = Util.parseObject(App.second)
        return o ? o.key : ""
    }

    // The badge with the account colour only makes sense with more than one account.
    readonly property bool multiAccount: accountCount.count > 1
    readonly property int shown: view.count

    // "Open in new window" is offered while there is room, or when the chat has its window (it
    // comes to the front then).
    function canDetach(accountId, convId) {
        const w = Util.parseObject(Windows.stateJson)
        if (!w || !w.windows)
            return false
        return w.windows.length < w.max || w.windows.some(x => x.accountId === accountId && x.convId === convId)
    }
    function focusList() {
        view.forceActiveFocus()
    }
    // For the screenshot hook: the end of the list, and the title of a row.
    function scrollToEnd() {
        view.positionViewAtEnd()
    }
    function titleAt(i) {
        return i >= 0 && i < rows.items.count ? rows.items.get(i).model.title : ""
    }
    function pick(i) {
        const shownRows = root.shownRows()
        if (i < 0 || i >= shownRows.length)
            return false
        view.currentIndex = i
        chosen(shownRows[i].accountId, shownRows[i].convId)
        return true
    }
    // Alt+Up and Alt+Down: the conversation above or below the selected one.
    function step(delta) {
        const shownRows = root.shownRows()
        const at = shownRows.findIndex(r => r.key === App.currentKey)
        return pick(at < 0 ? (delta > 0 ? 0 : shownRows.length - 1) : at + delta)
    }
    // Ctrl+Shift+U: the next conversation with unread messages (muted ones do not count),
    // after the selected one, then from the top.
    function nextUnread() {
        const shownRows = root.shownRows()
        const n = shownRows.length
        const at = shownRows.findIndex(r => r.key === App.currentKey)
        for (let k = 1; k <= n; k++) {
            const i = (at + k + n) % n
            if ((shownRows[i].unread > 0 || shownRows[i].markedUnread) && !shownRows[i].muted)
                return pick(i)
        }
        return false
    }
    // The row for "Open in split view" by key: the highlighted one, else the first that is not open.
    function splitCandidate() {
        const shownRows = root.shownRows()
        const cur = view.currentIndex >= 0 ? shownRows[view.currentIndex] : null
        if (cur && cur.key !== App.currentKey && cur.key !== secondKey)
            return cur
        return shownRows.find(r => r.key !== App.currentKey && r.key !== secondKey) || null
    }
    function matches(row, text) {
        const f = text.trim().toLowerCase()
        return f === "" || row.title.toLowerCase().includes(f) || row.preview.toLowerCase().includes(f)
            || row.accountName.toLowerCase().includes(f)
    }
    function refilter() {
        shownDirty = true
        const on = filter.trim() !== ""
        // Without a filter every row is in the group already (new rows join by default).
        if (!on && !filtered)
            return
        for (let i = 0; i < rows.items.count; i++) {
            const it = rows.items.get(i)
            // Only a change is written: every write moves the item between the groups.
            const want = matches(it.model, filter)
            if (it.inShown !== want)
                it.inShown = want
        }
        filtered = on
    }
    function shownRows() {
        if (shownDirty) {
            const out = []
            for (let i = 0; i < shownGroup.count; i++) {
                const m = shownGroup.get(i).model
                out.push({ key: m.key, accountId: m.accountId, convId: m.convId, unread: m.unread, muted: m.muted,
                          markedUnread: m.markedUnread === true })
            }
            shownCache = out
            shownDirty = false
        }
        return shownCache
    }
    onFilterChanged: refilter()

    Repeater {
        id: accountCount
        model: AccountsModel
        delegate: Item {}
    }

    DelegateModel {
        id: rows
        model: ConversationsModel
        filterOnGroup: "shown"
        groups: DelegateModelGroup {
            id: shownGroup
            name: "shown"
            includeByDefault: true
        }
        items.onChanged: root.refilter()
        delegate: ConversationItem {
            id: item
            required property int index
            required property var model
            width: ListView.view.width
            stale: model.stale === true
            markedUnread: model.markedUnread === true
            showAccount: root.multiAccount
            later: root.laterMarks[key] || ""
            hasDraft: root.draftMarks[key] === true
            selected: key === App.currentKey || key === root.secondKey
            focused: view.activeFocus && ListView.isCurrentItem
            onActivated: {
                view.currentIndex = index
                root.chosen(accountId, convId)
            }
            onContextRequested: {
                view.currentIndex = index
                convMenu.accountId = accountId
                convMenu.convId = convId
                convMenu.convTitle = title
                convMenu.accountName = accountName
                convMenu.isMuted = muted
                convMenu.unreadNow = unread > 0 || markedUnread
                // From the keyboard (the list has the focus) the menu opens at the row, not at
                // the mouse pointer.
                if (view.activeFocus)
                    convMenu.popup(item, Theme.s4, item.height / 2)
                else
                    convMenu.popup()
            }
        }
    }

    ListView {
        id: view
        anchors.fill: parent
        clip: true
        model: rows
        spacing: 2
        keyNavigationEnabled: true
        activeFocusOnTab: true
        boundsBehavior: Flickable.StopAtBounds
        Accessible.role: Accessible.List
        Accessible.name: App.tr("conversations-title", App.revision)
        ScrollBar.vertical: AppScrollBar { night: true }
        Keys.onReturnPressed: if (currentItem) currentItem.activated()
        Keys.onEnterPressed: if (currentItem) currentItem.activated()
        Keys.onMenuPressed: if (currentItem) currentItem.contextRequested()
        // Some account has conversations that are not loaded yet: scrolling near the end of the
        // list asks for the next page (the core keeps one request per account at a time). Only
        // a scroll asks, so a short filtered list does not pull in every page.
        onContentYChanged: moreTimer.restart()
        Timer {
            id: moreTimer
            interval: 150
            onTriggered: {
                if (App.conversationsMore && view.contentY + view.height >= view.contentHeight - 5 * Theme.rowHeight)
                    App.loadMoreConversations()
            }
        }
        // The list goes on: its end says so instead of looking like the last conversation.
        footer: Item {
            width: ListView.view ? ListView.view.width : 0
            height: App.conversationsMore ? Theme.rowHeight : 0
            visible: App.conversationsMore
            Txt {
                objectName: "conversationsMore"
                anchors.centerIn: parent
                text: App.tr("conversations-loading-more", App.revision)
                color: Theme.sidebarMuted
                font.pixelSize: Theme.fontSmall
                Accessible.role: Accessible.StaticText
                Accessible.name: text
            }
        }
        Keys.onPressed: event => {
            if (event.key === Qt.Key_F10 && (event.modifiers & Qt.ShiftModifier) && currentItem) {
                currentItem.contextRequested()
                event.accepted = true
            }
        }
    }
    readonly property alias contextMenu: convMenu
    // The menu of the n-th row, like the menu key (the interface report of `--ui-report` uses it).
    function openMenuOfRow(n) {
        view.currentIndex = n
        if (view.currentItem)
            view.currentItem.contextRequested()
    }
    AppMenu {
        id: convMenu
        objectName: "conversationMenu"
        property string accountId
        property string convId
        property string convTitle
        property string accountName
        property bool isMuted: false
        // Unread (a count or the mark): the entry then reads "Mark as read".
        property bool unreadNow: false
        // What the service of the account takes over; the rest is kept on this computer only.
        readonly property var caps: (Util.parseObject(Messaging.capsJson) || {})[accountId] || ({})
        background: Rectangle {
            implicitWidth: Theme.px(240)
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
        }
        MenuItem {
            text: App.tr("view-split-open", App.revision)
            onTriggered: root.splitRequested(convMenu.accountId, convMenu.convId)
        }
        MenuItem {
            text: App.tr("window-open", App.revision)
            enabled: root.canDetach(menu.accountId, menu.convId)
            onTriggered: root.windowRequested(menu.accountId, menu.convId)
        }
        MenuItem {
            text: App.tr("conversation-reply-later", App.revision)
            onTriggered: root.laterRequested(convMenu.accountId, convMenu.convId, convMenu.convTitle)
        }
        MenuItem {
            objectName: "markUnreadItem"
            text: App.tr(convMenu.unreadNow ? "conversation-mark-read" : "conversation-mark-unread", App.revision)
                + (convMenu.caps.markUnread === true ? "" : " " + App.tr("conversation-local-only", App.revision))
            onTriggered: Comfort.markUnread(convMenu.accountId, convMenu.convId, !convMenu.unreadNow)
        }
        MenuItem {
            objectName: "markAllReadItem"
            text: App.trArgs("conversation-mark-all-read", JSON.stringify({ account: convMenu.accountName }), App.revision)
            onTriggered: root.markAllReadRequested(convMenu.accountId, convMenu.accountName)
        }
        AppMenu {
            id: muteMenu
            objectName: "muteMenu"
            title: App.tr("conversation-mute", App.revision)
            background: Rectangle {
                implicitWidth: Theme.px(240)
                radius: Theme.radiusM
                color: Theme.card
                border.color: Theme.line
            }
            Repeater {
                model: [["1h", "conversation-mute-1h"], ["8h", "conversation-mute-8h"], ["1d", "conversation-mute-1d"],
                        ["1w", "conversation-mute-1w"], ["forever", "conversation-mute-forever"]]
                delegate: MenuItem {
                    required property var modelData
                    objectName: "mute-" + modelData[0]
                    text: App.tr(modelData[1], App.revision)
                    onTriggered: Comfort.muteChat(convMenu.accountId, convMenu.convId, modelData[0])
                }
            }
            MenuItem {
                enabled: false
                visible: convMenu.caps.muteChats !== true
                height: visible ? implicitHeight : 0
                text: App.tr("conversation-local-only-note", App.revision)
            }
        }
        MenuItem {
            objectName: "unmuteItem"
            visible: convMenu.isMuted
            height: visible ? implicitHeight : 0
            text: App.tr("conversation-unmute", App.revision)
            onTriggered: Comfort.muteChat(convMenu.accountId, convMenu.convId, "off")
        }
    }
    EmptyState {
        anchors.centerIn: parent
        width: parent.width - 2 * Theme.s4
        visible: view.count === 0
        night: true
        glyph: root.filter.trim() === "" ? "chat-circle-dots" : "magnifying-glass"
        title: App.tr(root.filter.trim() === "" ? "conversations-empty" : "conversations-no-match", App.revision)
        hint: root.filter.trim() === "" ? App.tr("conversations-empty-hint", App.revision) : ""
    }
}
