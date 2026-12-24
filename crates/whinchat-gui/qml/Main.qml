import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQml
import eu.whinchat.app

ApplicationWindow {
    id: win

    // Narrow windows show either the list or the history, with a back button.
    readonly property bool narrow: width < Theme.narrowBelow
    property bool chatOpen: false
    property bool addingAccount: false
    // The split view shows two conversations when it is on and the window is wide enough.
    readonly property bool splitActive: App.split && width >= Theme.splitBelow && !showSignIn
    // A dialog is open: the shortcuts of the main window rest.
    readonly property bool modalOpen: settings.visible || security.visible || switcher.visible || help.visible || calendarDialog.visible || contactsDialog.visible
        || laterView.visible || laterEditor.visible || bookmarksView.visible || bookmarkEditor.visible || mentionsView.visible || sharedStatus.visible
        || spaceRooms.visible || personVerify.visible || members.visible || callList.visible || keysView.visible || view0.dialogOpen || view1.dialogOpen
        || sidebar.conversationList.contextMenu.visible || helpDialog.visible || manual.visible || wizard.shown || readAllConfirm.visible
    readonly property alias keysViewItem: keysView
    readonly property alias wizardItem: wizard
    readonly property alias helpItem: helpDialog
    readonly property alias manualItem: manual
    readonly property alias pane0: view0
    readonly property alias sidebarItem: sidebar
    readonly property alias spaceRoomsDialog: spaceRooms
    readonly property alias readAllDialog: readAllConfirm
    readonly property alias sharedStatusDialog: sharedStatus
    readonly property string signInState: App.signInState
    readonly property bool showSignIn: !App.signedIn || addingAccount
        || signInState === "waiting" || signInState === "browser" || signInState === "failed"

    visible: true
    width: 1040
    height: 680
    minimumWidth: 360
    minimumHeight: 480
    title: Privacy.locked ? App.tr("app-name", App.revision) : Notifications.unread > 0
        ? App.trArgs("window-title-unread", JSON.stringify({ n: Notifications.unread }), App.revision)
        : App.tr("app-name", App.revision)
    color: Theme.canvas
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontBody
    Component.onCompleted: {
        App.init()
        Privacy.init()
        Notifications.init()
        Comfort.init()
        Calendar.init()
        Contacts.init()
        Focus.init()
        Quick.init()
        Pgp.init()
        Mls.init()
        LinkPreviews.init()
        CrashReports.init()
        Media.init()
        CallDevices.init()
        CrashReports.setQtVersion(Qt.version)
        Scheduler.init()
        Rules.init()
        Ai.init()
        Windows.init()
        Messaging.init()
        Convo.init()
        Calls.init()
        Notifications.windowActive(appInUse)
        // The first start of a new profile: the setup assistant (never for one that has an account
        // or a settings file, the core decides, docs/manual.md).
        if (!App.firstStartDone)
            wizard.open()
    }

    // The window is shown and the person works in it: no notification for what is open.
    readonly property bool inUse: active && visible
    // Also a chat window of its own counts (docs/windows.md).
    readonly property bool appInUse: inUse || Windows.focused > 0
    onAppInUseChanged: Notifications.windowActive(appInUse)
    // The main window is the one worked in: no chat window is (id 0 says so to the core).
    onActiveChanged: if (active) Windows.setWindowFocus(0, true)
    // Closing leaves the program in the tray when that is chosen and there is a tray. Without
    // it the program ends, also while chat windows of their own are open (they come back at
    // the next start when that is chosen).
    onClosing: close => {
        if (Notifications.keepInTray) {
            close.accepted = false
            // A recording does not go on in a window nobody sees: it pauses and is kept.
            Media.recordPause()
            win.hide()
        } else {
            Windows.beginQuit()
            Qt.quit()
        }
    }
    // Hidden to the tray or minimised: the camera of a call stops if the person chose that, and a
    // held push-to-talk key is let go (docs/device-privacy.md).
    onVisibilityChanged: CallDevices.setWindowHidden(win.visibility === Window.Hidden
        || win.visibility === Window.Minimized)
    // A click on a notification or on the tray icon.
    function showFromTray() {
        if (visibility === Window.Minimized)
            showNormal()
        else
            show()
        raise()
        requestActivate()
        if (App.currentKey !== "")
            chatOpen = true
    }
    Connections {
        target: Notifications
        function onShowRequestChanged() {
            win.showFromTray()
        }
        function onQuitRequestChanged() {
            Windows.beginQuit()
            Qt.quit()
        }
        // The tray icon went (or the choice was switched off) while the window is hidden in
        // the tray: the window must come back, or the program could not be reached any more.
        function onKeepInTrayChanged() {
            if (!Notifications.keepInTray && !win.visible)
                win.showFromTray()
        }
    }

    // Basic-style controls take their colours from the palette.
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

    Binding { target: Theme; property: "scale"; value: App.fontScale / 100 }
    Binding { target: Theme; property: "compact"; value: App.compact }
    Binding { target: Theme; property: "reducedMotion"; value: App.motionReduced }
    Binding { target: Theme; property: "mode"; value: App.theme }
    Binding { target: Theme; property: "accentChoice"; value: App.accent }
    Binding { target: Theme; property: "themeText"; value: App.themeJson(Theme.themeId) }
    Binding { target: Util; property: "language"; value: App.language || "en" }

    // ---- chats in windows of their own (docs/windows.md) ----
    function chatWindowAt(i) {
        return chatWins.instances.objectAt(i)
    }
    // A chat opens in a window of its own; one that has a window brings it to the front.
    function openInWindow(accountId, convId) {
        if (accountId !== "" && convId !== "")
            Windows.open(accountId, convId)
    }
    // The conversation of the pane the person works in.
    function detachCurrent() {
        if (splitActive && App.focusedPane === 1) {
            const o = Util.parseObject(App.second)
            if (o)
                openInWindow(o.accountId, o.convId)
        } else {
            openInWindow(App.currentAccountId, App.currentConvId)
        }
    }

    // Opens the settings on a page ("general", "accounts", "areas", "security", "privacy",
    // "connections"); `accountId` selects an account page or, for privacy, its data sheet.
    function openSettings(page, accountId) {
        settings.openPage(page || "general", accountId || "")
    }
    function openSecurity(accountId, convId, subject) {
        security.show(accountId, convId, subject)
    }
    function openMembers(accountId, convId) {
        members.show(accountId, convId)
    }
    function openPersonVerification(accountId, personId) {
        members.close()
        personVerify.show(accountId, personId)
    }
    function openAddAccount() {
        settings.close()
        addingAccount = true
    }
    function openPresence() {
        sidebar.openPresence()
    }
    function openQuickSwitcher(start) {
        switcher.show(start || "")
    }
    // The file gallery and the picture viewer of the open conversation (`--view gallery|viewer`).
    function openMediaGallery() {
        view0.openGallery()
    }
    function openMediaViewer() {
        pictureTimer.start()   // the history of the conversation has to be there first
    }
    Timer {
        id: pictureTimer
        interval: 700
        onTriggered: view0.viewPicture("", "")
    }
    // ---- reply later, bookmarks, snippets (local, see docs/quick-access.md) ----
    function openReplyLater() {
        laterView.open()
    }
    function openBookmarks() {
        bookmarksView.show()
    }
    function openMentions() {
        mentionsView.show()
    }
    function markReplyLater(accountId, convId, messageId, title) {
        laterEditor.startMark(accountId, convId, messageId, title)
    }
    function markCurrentReplyLater() {
        if (App.currentKey !== "")
            markReplyLater(App.currentAccountId, App.currentConvId, "", App.currentTitle)
    }
    function bookmarkMessage(accountId, convId, messageId, title, text, sender, sentMs) {
        bookmarkEditor.start(accountId, convId, messageId, title, text, sender, sentMs)
    }
    // The conversation (or the message of a bookmark or mark) opens in the pane the person works in.
    function openTarget(accountId, convId, messageId) {
        if (messageId !== "")
            openMessage(accountId, convId, messageId)
        else
            openConversation(accountId, convId)
    }
    function openSnippetPicker() {
        const v = splitActive && App.focusedPane === 1 ? view1 : view0
        v.composerItem.openSnippets()
    }
    // What the command palette asked the window to do (`Quick.uiActionJson`: {n, action, arg}).
    property int lastQuickAction: 0
    function runQuickAction(a) {
        switch (a.action) {
        case "settings": openSettings(a.arg); break
        case "area": App.selectArea(a.arg); break
        case "account": openSettings("accounts", a.arg); break
        case "later": openReplyLater(); break
        case "later-add": markCurrentReplyLater(); break
        case "bookmarks": openBookmarks(); break
        case "mentions": openMentions(); break
        case "bookmark-add":
            if (App.currentKey !== "")
                bookmarkMessage(App.currentAccountId, App.currentConvId, "", App.currentTitle, "", "", 0)
            break
        case "snippets": openSnippetPicker(); break
        case "window": detachCurrent(); break
        case "search": chatOpen = false; sidebar.focusSearch(); break
        case "calendar": openCalendar(); break
        case "people": openQuickSwitcher("@"); break
        case "shortcuts": openShortcutHelp(); break
        case "calls": openCallList(); break
        case "shared-status": sharedStatus.start(); break
        }
    }
    Connections {
        target: Quick
        function onUiActionJsonChanged() {
            const a = Util.parseObject(Quick.uiActionJson)
            if (a && a.n > win.lastQuickAction) {
                win.lastQuickAction = a.n
                Qt.callLater(() => win.runQuickAction(a))
            }
        }
    }
    // The contacts of all accounts; with `name` the card of that sender opens.
    function openContacts() {
        contactsDialog.openFor("", "", "")
    }
    function openContact(accountId, name, senderId) {
        contactsDialog.openFor(accountId, name, senderId || "")
    }
    function openShortcutHelp() {
        help.open()
    }
    // F1: the help (offline, built in). From there the shortcuts and the setup assistant.
    function openHelp() {
        helpDialog.open()
    }
    // The user manual with its search (built in, docs/manual.md).
    function openManual() {
        helpDialog.close()
        settings.close()
        manual.open()
    }
    function openSetupWizard() {
        settings.close()
        helpDialog.close()
        wizard.open()
    }
    // The account step of the assistant uses the sign-in page of the window.
    function addAccountFromWizard() {
        addingAccount = true
    }
    // The calls (docs/calls.md): the list, and the call the shortcuts act on (the one that runs; else the one that rings).
    function openCallList() {
        callList.show()
    }
    // The windows of the calls, for the screenshot hook.
    function ringWindowItem() {
        return ringWindow.visible ? ringWindow.content : null
    }
    function callWindowItem() {
        for (let i = 0; i < callWindows.instances.count; i++) {
            const w = callWindows.instances.objectAt(i)
            if (w && w.visible)
                return w.content
        }
        return null
    }
    function liveCall(state) {
        const calls = Util.parse(Calls.callsJson)
        return calls.find(c => c.state === state) || null
    }
    function currentCall() {
        return liveCall("active") || liveCall("reconnecting") || liveCall("connecting") || liveCall("calling")
    }
    function ringingCall() {
        const calls = Util.parse(Calls.callsJson)
        return calls.find(c => c.state === "ringing" && !c.silent) || calls.find(c => c.state === "ringing") || null
    }
    // The read-only calendar of all accounts that offer one.
    function openCalendar() {
        if (Calendar.available)
            calendarDialog.open()
    }
    // A conversation chosen in the list opens in the pane the person works in.
    function openConversation(accountId, convId) {
        if (chatWins.windowOf(accountId, convId)) {
            Windows.open(accountId, convId)
        } else if (splitActive && App.focusedPane === 1) {
            App.selectSecond(accountId, convId)
        } else {
            App.selectConversation(accountId, convId)
            chatOpen = true
        }
    }
    // A search hit: the conversation opens in the first pane, scrolled to the message.
    function openMessage(accountId, convId, messageId) {
        // shortcut: a chat in a window of its own is brought forward; the jump to the message is not made there
        if (chatWins.windowOf(accountId, convId)) {
            Windows.open(accountId, convId)
            return
        }
        App.openMessage(accountId, convId, messageId)
        chatOpen = true
    }
    function openInSplit(accountId, convId) {
        if (width < Theme.splitBelow)
            return
        App.setUi("split", "true")
        App.selectSecond(accountId, convId)
    }
    function closeSplit() {
        App.setUi("split", "false")
        App.selectSecond("", "")
    }
    function switchArea(n) {
        const id = n === 0 ? "" : AreasModel.idAt(n - 1)
        if (n === 0 || id !== "")
            App.selectArea(id)
    }
    function contains(root, item) {
        for (let i = item; i; i = i.parent) {
            if (i === root)
                return true
        }
        return false
    }
    // F6 and Shift+F6: the areas, the list, the messages and the composer of each pane in turn.
    function cycleFocus(delta) {
        const zones = [
            { item: rail, go: () => rail.focusFirst() },
            { item: sidebar, go: () => sidebar.conversationList.focusList() },
            { item: view0.messageList, go: () => view0.focusMessages() },
            { item: view0.composerItem, go: () => view0.focusInput() },
            { item: view1.messageList, go: () => view1.focusMessages() },
            { item: view1.composerItem, go: () => view1.focusInput() }
        ].filter(z => z.item.visible)
        if (zones.length === 0)
            return
        let at = zones.findIndex(z => contains(z.item, activeFocusItem))
        if (at < 0)
            at = delta > 0 ? -1 : 0
        zones[(at + delta + zones.length) % zones.length].go()
    }
    // Keys and trust: own keys, contacts' keys with their levels, Matrix device verification.
    function openKeys() {
        keysView.open()
    }
    function closePopups() {
        keysView.close()
        switcher.close()
        laterView.close()
        laterEditor.close()
        bookmarksView.close()
        mentionsView.close()
        callList.close()
        bookmarkEditor.close()
        sharedStatus.close()
        help.close()
        helpDialog.close()
        manual.close()
        calendarDialog.close()
        settings.closePopups()
        security.close()
        spaceRooms.close()
        readAllConfirm.close()
        members.close()
        personVerify.close()
        sidebar.closePopups()
        rail.closePopups()
        view0.closeMedia()
        view1.closeMedia()
    }
    // The panic lock: every dialog closes, the lock screen covers the window (LockScreen.qml).
    Connections {
        target: Privacy
        function onLockedChanged() {
            if (Privacy.locked) {
                win.closePopups()
                win.chatOpen = false
                // No sound goes on behind the lock screen, and a microphone that is open closes
                // (a recording pauses and is kept for after the unlock).
                Media.stop()
                Media.recordPause()
            }
        }
    }
    // The key combination is the person's choice (settings, Security); the tray menu has the same.
    Shortcut {
        sequence: Privacy.panicShortcut
        context: Qt.ApplicationShortcut
        enabled: Privacy.panicShortcut !== "" && !Privacy.locked
        onActivated: Privacy.panicLock()
    }

    onSignInStateChanged: if (signInState === "done") {
        // The setup assistant goes on with its next step; else the core's suggestion of label,
        // colour, abbreviation and area is shown for adjusting.
        const inWizard = wizard.waiting
        if (inWizard)
            wizard.resume(true)
        addingAccount = false
        if (!inWizard && App.lastAddedAccount !== "")
            Qt.callLater(() => win.openSettings("accounts", App.lastAddedAccount))
    }
    // The sign-in page was left by its back button: the assistant comes back.
    onAddingAccountChanged: if (!addingAccount && wizard.waiting)
        wizard.resume(false)

    Shortcut {
        sequence: "Escape"
        enabled: win.narrow && win.chatOpen && !win.showSignIn && !win.modalOpen
        onActivated: win.chatOpen = false
    }
    // The shortcuts are fixed; docs/shortcuts.md and the help dialog list them.
    Shortcut {
        sequence: "Ctrl+,"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: win.openSettings("general")
    }
    Shortcut {
        sequence: "Ctrl+K"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: win.openQuickSwitcher()
    }
    Shortcut {
        sequence: "Ctrl+Shift+C"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: win.openContacts()
    }
    // Focus: ends the profile that is on, else opens the menu to start one.
    Shortcut {
        sequence: "Ctrl+Shift+F"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: {
            if (Focus.activeId !== "")
                Focus.end()
            else
                sidebar.openFocus()
        }
    }
    Shortcut {
        sequence: "Ctrl+Shift+N"
        enabled: !win.showSignIn && !win.modalOpen && (App.currentKey !== "" || (win.splitActive && App.focusedPane === 1))
        onActivated: win.detachCurrent()
    }
    Shortcut {
        sequences: ["Ctrl+Tab"]
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: chatWins.cycle(1)
    }
    Shortcut {
        sequences: ["Ctrl+Shift+Tab", "Ctrl+Shift+Backtab"]
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: chatWins.cycle(-1)
    }
    Shortcut {
        sequence: "Ctrl+Shift+L"
        enabled: !win.showSignIn && !win.modalOpen && App.currentKey !== ""
        onActivated: win.markCurrentReplyLater()
    }
    Shortcut {
        sequence: "Ctrl+Shift+B"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: win.openBookmarks()
    }
    Shortcut {
        sequence: "Ctrl+Shift+M"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: win.openMentions()
    }
    // Calls: answer, decline, hang up, mute, camera. Ctrl+Alt+<letter> is not used by the app, the text
    // fields or the panic lock's default (Ctrl+Alt+L); PanicKeys.js refuses these as the panic key.
    Shortcut {
        sequence: "Ctrl+Alt+A"
        context: Qt.ApplicationShortcut
        enabled: !win.showSignIn && !Privacy.locked && win.ringingCall() !== null
        onActivated: {
            const c = win.ringingCall()
            if (c)
                Calls.accept(c.account, c.call, c.kind)
        }
    }
    Shortcut {
        sequence: "Ctrl+Alt+D"
        context: Qt.ApplicationShortcut
        enabled: !win.showSignIn && !Privacy.locked && win.ringingCall() !== null
        onActivated: {
            const c = win.ringingCall()
            if (c)
                Calls.decline(c.account, c.call)
        }
    }
    Shortcut {
        sequence: "Ctrl+Alt+H"
        context: Qt.ApplicationShortcut
        enabled: !Privacy.locked && win.currentCall() !== null
        onActivated: {
            const c = win.currentCall()
            if (c)
                Calls.hangup(c.account, c.call)
        }
    }
    Shortcut {
        sequence: "Ctrl+Alt+M"
        context: Qt.ApplicationShortcut
        enabled: !Privacy.locked && win.currentCall() !== null
        onActivated: {
            const c = win.currentCall()
            if (c)
                Calls.setMute(c.account, c.call, !c.muted)
        }
    }
    Shortcut {
        sequence: "Ctrl+Alt+V"
        context: Qt.ApplicationShortcut
        enabled: !Privacy.locked && win.currentCall() !== null && win.currentCall().kind === "video"
        onActivated: {
            const c = win.currentCall()
            if (c)
                Calls.setVideo(c.account, c.call, !c.videoOn)
        }
    }
    Shortcut {
        sequence: "Ctrl+Shift+K"
        enabled: !win.showSignIn && !win.modalOpen && Calendar.available
        onActivated: win.openCalendar()
    }
    Shortcut {
        sequence: "Ctrl+F"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: {
            win.chatOpen = false
            sidebar.focusSearch()
        }
    }
    Shortcut {
        sequences: ["Ctrl+/", "?"]
        enabled: !win.showSignIn && !switcher.visible && !help.visible && !wizard.shown
        onActivated: win.openShortcutHelp()
    }
    // F1: the help. It rests under a dialog, as the other keys do; F1 is refused as the panic key
    // and as the push-to-talk key (PanicKeys.js).
    Shortcut {
        sequence: "F1"
        enabled: !win.modalOpen
        onActivated: win.openHelp()
    }
    Shortcut {
        sequence: "Alt+Up"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: sidebar.conversationList.step(-1)
    }
    Shortcut {
        sequence: "Alt+Down"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: sidebar.conversationList.step(1)
    }
    Shortcut {
        sequence: "Ctrl+Shift+U"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: sidebar.conversationList.nextUnread()
    }
    // The first unread message of the conversation the person works in (the line "New").
    Shortcut {
        sequence: "Shift+PgUp"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: (win.splitActive && App.focusedPane === 1 ? view1 : view0).jumpToNew()
    }
    Shortcut {
        sequence: "F6"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: win.cycleFocus(1)
    }
    Shortcut {
        sequence: "Shift+F6"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: win.cycleFocus(-1)
    }
    Shortcut {
        sequence: "Ctrl+Alt+Right"
        enabled: !win.showSignIn && !win.modalOpen
        onActivated: {
            const r = sidebar.conversationList.splitCandidate()
            if (r)
                win.openInSplit(r.accountId, r.convId)
        }
    }
    Shortcut {
        sequence: "Ctrl+Alt+Left"
        enabled: !win.showSignIn && !win.modalOpen && App.split
        onActivated: win.closeSplit()
    }
    // Ctrl+1 is the area All, Ctrl+2 the first area, and so on.
    Instantiator {
        model: 9
        delegate: Shortcut {
            required property int index
            sequence: "Ctrl+" + (index + 1)
            enabled: !win.showSignIn && !win.modalOpen
            onActivated: win.switchArea(index)
        }
    }

    // The pane the focus is in is the one that counts as read.
    onActiveFocusItemChanged: {
        if (!splitActive)
            return
        if (contains(view1, activeFocusItem))
            App.focusPane(1)
        else if (contains(view0, activeFocusItem))
            App.focusPane(0)
    }
    onSplitActiveChanged: if (!splitActive) App.focusPane(0)

    ColumnLayout {
        anchors.fill: parent
        spacing: 0
        // The window rests (no mouse, no Tab) behind the setup assistant.
        enabled: !wizard.shown

        ErrorBar {
            Layout.fillWidth: true
        }
        UpdateNotice {
            Layout.fillWidth: true
        }
        PanicShortcutNotice {
            Layout.fillWidth: true
            onChangeRequested: win.openSettings("security")
        }
        // The screen is shared in a call: cannot be closed, has the stop button.
        SharingStrip {
            Layout.fillWidth: true
        }
        Item {
            Layout.fillWidth: true
            Layout.fillHeight: true

            SignInView {
                anchors.fill: parent
                visible: win.showSignIn
                canGoBack: win.addingAccount
                onClosed: win.addingAccount = false
            }

            RowLayout {
                anchors.fill: parent
                visible: !win.showSignIn
                spacing: 0

                Rail {
                    id: rail
                    visible: !win.narrow || !win.chatOpen
                    compact: win.narrow
                    Layout.fillHeight: true
                    Layout.preferredWidth: win.narrow ? Theme.railCompactWidth : Theme.railWidth
                    onCalendarRequested: win.openCalendar()
                    onMarkAllReadRequested: (accountId, areaId, spaceId, name) => readAllConfirm.ask(accountId, areaId, spaceId, name)
                    onContactsRequested: win.openContacts()
                    onLaterRequested: win.openReplyLater()
                    onBookmarksRequested: win.openBookmarks()
                    onMentionsRequested: win.openMentions()
                    onCallsRequested: win.openCallList()
                    onSettingsRequested: win.openSettings("general")
                    onHelpRequested: win.openHelp()
                }
                Sidebar {
                    id: sidebar
                    visible: !win.narrow || !win.chatOpen
                    Layout.fillHeight: true
                    Layout.fillWidth: win.narrow
                    Layout.preferredWidth: Theme.sidebarWidth
                    onChosen: (accountId, convId) => win.openConversation(accountId, convId)
                    onSplitRequested: (accountId, convId) => win.openInSplit(accountId, convId)
                    onWindowRequested: (accountId, convId) => win.openInWindow(accountId, convId)
                    onMessageRequested: (accountId, convId, messageId) => win.openMessage(accountId, convId, messageId)
                    onLaterRequested: (accountId, convId, title) => win.markReplyLater(accountId, convId, "", title)
                    onAccountsRequested: id => win.openSettings("accounts", id)
                    onFocusSettingsRequested: win.openSettings("focus")
                    onSharedStatusRequested: sharedStatus.start()
                    onContactRequested: (accountId, name) => win.openContact(accountId, name, "")
                    onSpaceRoomsRequested: (accountId, spaceId, name, invited) => spaceRooms.show(accountId, spaceId, name, invited)
                    onMarkAllReadRequested: (accountId, areaId, spaceId, name) => readAllConfirm.ask(accountId, areaId, spaceId, name)
                }
                Item {
                    id: panes
                    visible: (!win.narrow || win.chatOpen) && !(win.narrow && threadPanel.open)
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    property real dragRatio: -1
                    // Share of the width of the first pane, kept so that both panes stay usable.
                    readonly property real ratio: Math.min(1 - minShare, Math.max(minShare,
                        dragRatio >= 0 ? dragRatio : App.splitRatio / 100))
                    readonly property real minShare: Math.min(0.5, Theme.px(300) / Math.max(1, width))

                    MessageView {
                        id: view0
                        pane: 0
                        split: win.splitActive
                        narrow: win.narrow
                        height: parent.height
                        width: win.splitActive ? Math.round(panes.width * panes.ratio) - Math.floor(divider.width / 2) : panes.width
                        onBackRequested: win.chatOpen = false
                        onWindowRequested: (accountId, convId) => win.openInWindow(accountId, convId)
                        onSecurityRequested: (accountId, convId, subject) => win.openSecurity(accountId, convId, subject)
                        onMembersRequested: (accountId, convId) => win.openMembers(accountId, convId)
                        onContactRequested: (accountId, name) => win.openContact(accountId, name, "")
                        onReplyLaterRequested: (accountId, convId, messageId, title) => win.markReplyLater(accountId, convId, messageId, title)
                        onBookmarkRequested: (accountId, convId, messageId, title, text, sender, sentMs) => win.bookmarkMessage(accountId, convId, messageId, title, text, sender, sentMs)
                        onLaterSnoozeRequested: (accountId, convId, title) => laterEditor.startSnooze(accountId, convId, title)
                        onThreadRequested: (accountId, convId, rootId) => Convo.threadOpen(accountId, convId, rootId)
                    }
                    // The divider: drag it, or focus it and press Left or Right.
                    Rectangle {
                        id: divider
                        visible: win.splitActive
                        x: view0.width
                        width: Theme.px(8)
                        height: parent.height
                        color: dragArea.pressed || activeFocus ? Theme.accent : dragArea.containsMouse ? Theme.outline : Theme.line
                        border.width: activeFocus ? 2 : 0
                        border.color: Theme.focus
                        activeFocusOnTab: true
                        Accessible.role: Accessible.Splitter
                        Accessible.name: App.tr("view-split-divider", App.revision)
                        Accessible.description: App.trArgs("view-split-ratio", JSON.stringify({ n: App.splitRatio }), App.revision)
                        Keys.onLeftPressed: App.setUi("splitRatio", String(App.splitRatio - 5))
                        Keys.onRightPressed: App.setUi("splitRatio", String(App.splitRatio + 5))
                        MouseArea {
                            id: dragArea
                            anchors.fill: parent
                            anchors.leftMargin: -Theme.s1
                            anchors.rightMargin: -Theme.s1
                            hoverEnabled: true
                            cursorShape: Qt.SplitHCursor
                            onPressed: divider.forceActiveFocus()
                            onPositionChanged: mouse => {
                                if (pressed)
                                    panes.dragRatio = panes.mapFromItem(dragArea, mouse.x, 0).x / panes.width
                            }
                            onReleased: {
                                if (panes.dragRatio >= 0)
                                    App.setUi("splitRatio", String(Math.round(panes.ratio * 100)))
                                panes.dragRatio = -1
                            }
                        }
                    }
                    MessageView {
                        id: view1
                        pane: 1
                        split: true
                        visible: win.splitActive
                        x: divider.x + divider.width
                        height: parent.height
                        width: panes.width - x
                        onCloseRequested: win.closeSplit()
                        onWindowRequested: (accountId, convId) => win.openInWindow(accountId, convId)
                        onSecurityRequested: (accountId, convId, subject) => win.openSecurity(accountId, convId, subject)
                        onMembersRequested: (accountId, convId) => win.openMembers(accountId, convId)
                        onContactRequested: (accountId, name) => win.openContact(accountId, name, "")
                        onReplyLaterRequested: (accountId, convId, messageId, title) => win.markReplyLater(accountId, convId, messageId, title)
                        onBookmarkRequested: (accountId, convId, messageId, title, text, sender, sentMs) => win.bookmarkMessage(accountId, convId, messageId, title, text, sender, sentMs)
                        onLaterSnoozeRequested: (accountId, convId, title) => laterEditor.startSnooze(accountId, convId, title)
                        onThreadRequested: (accountId, convId, rootId) => Convo.threadOpen(accountId, convId, rootId)
                    }
                }
                ThreadPanel {
                    id: threadPanel
                    // A thread of a chat that has a window of its own shows there.
                    owns: t => !chatWins.windowOf(t.accountId, t.convId)
                    Layout.fillHeight: true
                    Layout.preferredWidth: win.narrow ? parent.width : Theme.px(340)
                    Layout.fillWidth: win.narrow
                    onCloseRequested: Convo.threadClose()
                }
            }
        }
    }
    SetupWizard {
        id: wizard
        anchors.fill: parent
        z: 100
        onAddAccountRequested: win.addAccountFromWizard()
    }
    HelpDialog {
        id: helpDialog
        onShortcutsRequested: {
            helpDialog.close()
            win.openShortcutHelp()
        }
        onSetupRequested: win.openSetupWizard()
        onManualRequested: win.openManual()
    }
    ManualDialog {
        id: manual
    }
    PgpDialogs {}
    SettingsDialog {
        id: settings
        onSetupRequested: win.openSetupWizard()
        onHelpRequested: win.openHelp()
        onManualRequested: win.openManual()
        onAddAccountRequested: win.openAddAccount()
        onContactsRequested: win.openContacts()
        onScheduledRequested: scheduledList.open()
        onKeysRequested: win.openKeys()
    }
    KeysView {
        id: keysView
        onVerifyDeviceRequested: accountId => personVerify.show(accountId)
    }
    SecurityDialog {
        id: security
    }
    SpaceRoomsDialog {
        id: spaceRooms
    }
    // "Mark all as read" of an account, an area or a space asks first (docs/comfort.md).
    ConfirmDialog {
        id: readAllConfirm
        objectName: "readAllConfirm"
        property string accountId
        property string areaId
        property string spaceId
        property string name
        function ask(account, area, space, label) {
            accountId = account
            areaId = area
            spaceId = space
            name = label
            open()
        }
        title: App.tr("mark-all-read-title", App.revision)
        message: App.trArgs("mark-all-read-text", JSON.stringify({ name: name }), App.revision)
        confirmText: App.tr("mark-all-read-ok", App.revision)
        onConfirmed: Comfort.markAllRead(accountId, areaId, spaceId)
    }
    MembersDialog {
        id: members
        onVerifyRequested: (accountId, personId) => win.openPersonVerification(accountId, personId)
    }
    // Verification of another person: opened by the person's click, or by a request of someone
    // else (never accepted for them: the dialog only offers to accept or decline).
    VerifyDialog {
        id: personVerify
    }
    Connections {
        target: App
        function onVerifyJsonChanged() {
            const v = Util.parseObject(App.verifyJson)
            if (v && v.state === "requested" && v.with && !personVerify.opened)
                personVerify.show(v.account, v.with)
        }
    }
    QuickSwitcher {
        id: switcher
        onChosen: (accountId, convId) => win.openConversation(accountId, convId)
    }
    ShortcutHelp {
        id: help
    }
    ReplyLaterView {
        id: laterView
        onOpenRequested: (accountId, convId, messageId) => win.openTarget(accountId, convId, messageId)
        onSnoozeRequested: (accountId, convId, title) => laterEditor.startSnooze(accountId, convId, title)
    }
    ReplyLaterEditor {
        id: laterEditor
    }
    SharedStatusDialog {
        id: sharedStatus
    }
    BookmarksView {
        id: bookmarksView
        onOpenRequested: (accountId, convId, messageId) => win.openTarget(accountId, convId, messageId)
        onEditRequested: (accountId, convId, messageId, title) => bookmarkEditor.start(accountId, convId, messageId, title, "", "", 0)
    }
    MentionsView {
        id: mentionsView
        onOpenRequested: (accountId, convId, messageId) => win.openTarget(accountId, convId, messageId)
    }
    BookmarkEditor {
        id: bookmarkEditor
    }
    CalendarDialog {
        id: calendarDialog
    }
    CallList {
        id: callList
        onShowRequested: (accountId, callId) => {
            callList.close()
            callWindows.raiseCall(accountId, callId)
        }
    }
    // The ring and the windows of the calls that run (docs/calls.md).
    CallRingWindow {
        id: ringWindow
    }
    CallWindows {
        id: callWindows
    }
    ContactsDialog {
        id: contactsDialog
        onConversationRequested: (accountId, convId) => {
            contactsDialog.close()
            win.openConversation(accountId, convId)
        }
    }
    LockScreen {
        id: lockScreen
    }
    ScheduledList {
        id: scheduledList
    }
    MissedScheduledDialog {
        id: missedScheduled
    }
    ScreenshotHook {
        window: win
    }
    // Last: the screenshot hook takes the first item of the window for the picture.
    ChatWindows {
        id: chatWins
        host: win
        onMainRequested: win.showFromTray()
        onContactRequested: (accountId, name) => win.openContact(accountId, name, "")
        onVerifyRequested: (accountId, personId) => win.openPersonVerification(accountId, personId)
        onReattachRequested: (accountId, convId) => {
            win.openConversation(accountId, convId)
            win.showFromTray()
        }
    }
}
