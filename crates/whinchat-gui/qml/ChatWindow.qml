import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "WindowGeometry.js" as Geo

// A chat in a window of its own (docs/windows.md): the message view and the composer of one
// conversation, bound to the entry `winId` of Windows.stateJson. The main window builds one per
// entry. Messages, drafts, unread counters and the connections are the core's, shared with the
// main window; this file holds the window, its place, and the keys.
ApplicationWindow {
    id: root
    required property int winId
    // A window of its own, not a child of the main window: while the main window sits hidden in
    // the tray, a window that is transient for it would stay hidden too.
    transientParent: null
    // The windows of the app in a row for Ctrl+Tab (the main window asks the others).
    signal cycleRequested(int delta)
    // What a window of its own leaves to the main window: the contact card, the verification.
    signal contactRequested(string accountId, string name)
    signal verifyRequested(string accountId, string personId)
    // Ctrl+Shift+N: the chat goes back into the main window.
    signal reattachRequested(string accountId, string convId)

    readonly property var wstate: Util.parseObject(Windows.stateJson)
    readonly property var info: wstate && wstate.windows ? (wstate.windows.find(w => w.id === winId) || null) : null
    readonly property string chatName: info ? info.title : ""
    readonly property string windowName: App.trArgs("window-chat-name", JSON.stringify({ name: chatName }), App.revision)
    readonly property bool modalOpen: security.visible || members.visible || laterEditor.visible || bookmarkEditor.visible
        || help.visible || view.dialogOpen
    // The person works in this window: it counts what is shown here as read.
    readonly property bool inUse: active && visibility !== Window.Minimized && visibility !== Window.Hidden && visible
    readonly property alias messages: view
    readonly property alias threadPanel: threadPanel

    function raiseWindow() {
        if (visibility === Window.Minimized)
            showNormal()
        else
            show()
        raise()
        requestActivate()
    }
    // The panic lock: nothing stays open behind the lock screen or comes back after it.
    function closeDialogs() {
        security.close()
        members.close()
        laterEditor.close()
        bookmarkEditor.close()
        help.close()
        view.closeMedia()
    }
    function closeWindow() {
        closeOwnThread()
        Windows.close(winId)
    }
    // Restores the remembered place on a screen that exists now.
    function place() {
        const screens = Qt.application.screens.map(s => ({ x: s.virtualX, y: s.virtualY, width: s.width, height: s.height }))
        const g = Geo.clamp(info ? info.geometry : null, screens, minimumWidth, minimumHeight)
        if (g) {
            x = g.x
            y = g.y
            width = g.w
            height = g.h
        }
    }
    // Where the window is now, once it stands still for a moment.
    function rememberPlace() {
        if (visibility === Window.Windowed)
            Windows.setGeometry(winId, x, y, width, height)
    }

    width: 560
    height: 680
    minimumWidth: 320
    minimumHeight: 360
    visible: !Privacy.locked
    title: Privacy.locked ? App.tr("app-name", App.revision) : windowName
    color: Theme.canvas
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontBody
    Component.onCompleted: {
        place()
        placed.start()
        // The core counts a new window as worked in only when it says so.
        if (inUse)
            Windows.setWindowFocus(winId, true)
    }
    onInUseChanged: Windows.setWindowFocus(winId, inUse)
    onClosing: close => {
        close.accepted = true
        closeOwnThread()
        Windows.close(winId)
    }
    onXChanged: placed.restart()
    onYChanged: placed.restart()
    onWidthChanged: placed.restart()
    onHeightChanged: placed.restart()
    Connections {
        target: Privacy
        function onLockedChanged() {
            if (Privacy.locked)
                root.closeDialogs()
        }
    }
    // Raised by a click on a notification, the Open entries of the main window and so on.
    Connections {
        target: Windows
        function onStateJsonChanged() {
            const r = root.wstate ? root.wstate.raise : null
            if (r && r.id === root.winId && r.n > root.lastRaise) {
                root.lastRaise = r.n
                root.raiseWindow()
            }
        }
    }
    property int lastRaise: root.wstate && root.wstate.raise && root.wstate.raise.id === winId ? root.wstate.raise.n : 0
    Timer {
        id: placed
        interval: 600
        onTriggered: root.rememberPlace()
    }

    palette {
        window: Theme.canvas
        windowText: Theme.text
        base: Theme.card
        text: Theme.text
        button: Theme.card
        buttonText: Theme.text
        highlight: Theme.accent
        highlightedText: Theme.accentText
        dark: Theme.muted
        mid: Theme.line
        light: Theme.card
        toolTipBase: Theme.sidebar
        toolTipText: Theme.sidebarText
    }

    // The title of a window is its accessible name: "Chat: <name>".
    // Esc only closes what is open (a dialog, the emoji picker, a quote); the window stays.
    Shortcut {
        sequence: "Ctrl+W"
        enabled: !root.modalOpen
        onActivated: root.closeWindow()
    }
    Shortcut {
        sequences: ["Ctrl+Tab"]
        onActivated: root.cycleRequested(1)
    }
    Shortcut {
        sequences: ["Ctrl+Shift+Tab", "Ctrl+Shift+Backtab"]
        onActivated: root.cycleRequested(-1)
    }
    // F6: the messages and the composer in turn.
    Shortcut {
        sequences: ["F6", "Shift+F6"]
        enabled: !root.modalOpen
        onActivated: {
            if (view.composerItem.input.activeFocus)
                view.focusMessages()
            else
                view.focusInput()
        }
    }
    // The first unread message of the window's conversation (the line "New").
    Shortcut {
        sequence: "Shift+PgUp"
        enabled: !root.modalOpen
        onActivated: view.jumpToNew()
    }
    Shortcut {
        sequence: "Ctrl+Shift+N"
        enabled: !root.modalOpen && root.info !== null
        onActivated: root.reattachRequested(root.info.accountId, root.info.convId)
    }
    Shortcut {
        sequences: ["Ctrl+/", "?"]
        enabled: !root.modalOpen
        onActivated: help.open()
    }

    WindowMessagesModel {
        id: rows
        Component.onCompleted: attach(root.winId)
    }
    // The thread of this chat opens beside the messages (or over them in a narrow window).
    readonly property bool threadFull: width < Theme.px(640)
    // The core holds one thread: it shows here when it is one of this window's chat.
    function ownsThread(t) {
        return info !== null && t.accountId === info.accountId && t.convId === info.convId
    }
    function closeOwnThread() {
        const t = Util.parseObject(Convo.threadJson)
        if (t !== null && ownsThread(t))
            Convo.threadClose()
    }
    RowLayout {
        anchors.fill: parent
        spacing: 0
        MessageView {
            id: view
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: !(root.threadFull && threadPanel.open)
            windowInfo: root.info
            windowModel: rows
            onCloseRequested: root.closeWindow()
            onSecurityRequested: (accountId, convId, subject) => security.show(accountId, convId, subject)
            onMembersRequested: (accountId, convId) => members.show(accountId, convId)
            onContactRequested: (accountId, name) => root.contactRequested(accountId, name)
            onReplyLaterRequested: (accountId, convId, messageId, title) => laterEditor.startMark(accountId, convId, messageId, title)
            onBookmarkRequested: (accountId, convId, messageId, title, text, sender, sentMs) => bookmarkEditor.start(accountId, convId, messageId, title, text, sender, sentMs)
            onLaterSnoozeRequested: (accountId, convId, title) => laterEditor.startSnooze(accountId, convId, title)
            onThreadRequested: (accountId, convId, rootId) => Convo.threadOpen(accountId, convId, rootId)
        }
        ThreadPanel {
            id: threadPanel
            Layout.fillHeight: true
            Layout.preferredWidth: root.threadFull ? root.width : Math.round(Math.min(Theme.px(340), root.width * 0.45))
            Layout.fillWidth: root.threadFull
            owns: t => root.ownsThread(t)
            onCloseRequested: Convo.threadClose()
        }
    }
    SecurityDialog {
        id: security
    }
    ShortcutHelp {
        id: help
    }
    MembersDialog {
        id: members
        onVerifyRequested: (accountId, personId) => root.verifyRequested(accountId, personId)
    }
    ReplyLaterEditor {
        id: laterEditor
    }
    BookmarkEditor {
        id: bookmarkEditor
    }
}
