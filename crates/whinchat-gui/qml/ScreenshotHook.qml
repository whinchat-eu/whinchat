import QtQuick
import QtQml.Models
import QtQuick.Controls.Basic
import eu.whinchat.app

// Test hook of `--screenshot`: selects an area and a conversation, opens a view,
// saves the window to a file and quits. Inactive in normal runs (docs/gui-contract.md).
Item {
    id: hook

    required property var window
    readonly property var spec: App.screenshotSpec ? JSON.parse(App.screenshotSpec) : null

    DelegateModel {
        id: convs
        model: ConversationsModel
        delegate: Item {}
    }

    function accountAt(n) {
        return AccountsModel.idAt(n === null || n === undefined ? 0 : n)
    }
    function openView(name, accountId) {
        switch (name) {
        case "settings": window.openSettings("general"); break
        case "accounts": window.openSettings("accounts"); break
        case "accountSettings": window.openSettings("accounts", accountId); break
        case "dataSheet": window.openSettings("privacy", accountId); break
        case "trafficLog": window.openSettings("connections"); break
        case "backup": window.openSettings("backup"); break
        case "privacy": window.openSettings("privacy"); break
        case "notifications": window.openSettings("notifications"); break
        case "crashReports": window.openSettings("crash"); break
        case "security":
            if (App.currentKey !== "")
                window.openSecurity(App.currentAccountId, App.currentConvId, App.currentTitle)
            else
                window.openSecurity(accountId, "", "")
            break
        case "addAccount": window.openAddAccount(); break
        case "quickSwitcher": window.openQuickSwitcher(); break
        case "shortcutHelp": window.openShortcutHelp(); break
        case "help": window.openHelp(); break
        // The manual, and the manual with a search for a word that every language has.
        case "manual": window.openManual(); break
        // The settings of the first account, scrolled to "Calls: allow peers in the local network".
        case "accountPrivatePeers":
            window.openSettings("accounts", accountId)
            later2.run(() => scrollTo("callsPrivatePeers"), 600)
            break
        // The passphrase of an import whose key needs 512 MiB of memory: the cost warning.
        case "importCost":
            window.openSettings("backup")
            later2.run(() => reporter.eachObject(window, o => {
                if (o.objectName === "importPass") {
                    o.costMib = 512
                    o.open()
                }
            }), 500)
            break
        case "manualSearch":
            window.openManual()
            later2.run(() => { window.manualItem.field.text = "VPN" }, 300)
            break
        // The setup assistant, at a step (`wizard`, `wizard:privacy`); the demo does not show it by itself.
        case "wizard": window.openSetupWizard(); break
        // A demo error with its next step and details (a failed edit of somebody else's message).
        case "errorDemo": errorDemo(); break
        case "callList": window.openCallList(); break
        // A call to the open conversation, answered by the demo's scripted peer; the picture is
        // taken when the call is running (the longer wait is in `save`).
        case "callActive":
            if (App.currentKey !== "")
                Calls.start(App.currentAccountId, App.currentConvId, window.pane0.videoCallsOn ? "video" : "audio")
            break
        // The same, and the screen is shared once the call is running (the demo's synthetic
        // screen: no real screen, no portal).
        case "callSharing":
            if (App.currentKey !== "")
                Calls.start(App.currentAccountId, App.currentConvId, "video")
            later2.run(() => {
                const rows = Util.parse(Calls.callsJson) || []
                for (let i = 0; i < rows.length; i++) {
                    if (rows[i].state === "active")
                        Calls.setScreenShare(rows[i].account, rows[i].call, true)
                }
            }, 1800)
            break
        case "chatWindow": window.openInWindow(App.currentAccountId, App.currentConvId); break
        case "gallery": window.openMediaGallery(); break
        case "viewer": window.openMediaViewer(); break
        case "formatBar": formatBar(); break
        case "pollCreate": pollCreate(); break
        case "pinned": later2.run(() => window.pane0.pinnedBar.openList(), 400); break
        case "thread":
            later2.run(() => {
                Convo.threadOpen(App.currentAccountId, App.currentConvId, "m4-3")
                later2.run(() => window.pane0.jumpToMessage("m4-3"), 300)
            }, 300)
            break
        case "chatThread": {
            // The chat leaves the main window: its ids are taken first.
            const account = App.currentAccountId
            const conv = App.currentConvId
            window.openInWindow(account, conv)
            later2.run(() => {
                window.chatWindowAt(0).width = 900
                Convo.threadOpen(account, conv, "m4-3")
                later2.run(() => window.chatWindowAt(0).messages.jumpToMessage("m4-3"), 300)
            }, 500)
            break
        }
        case "pollCard": later2.run(() => window.pane0.jumpToMessage("m2-4"), 500); break
        case "threadCard": later2.run(() => window.pane0.jumpToMessage("m4-3"), 500); break
        case "conversationMenu": window.sidebarItem.conversationList.openMenuOfRow(0); break
        case "calendar": window.openCalendar(); break
        case "contacts": window.openContacts(); break
        case "keys": Pgp.seedDemo(); window.openKeys(); break
        case "keysVerify":
            Pgp.seedDemo()
            window.openKeys()
            later2.run(() => window.keysViewItem.showVerify(""), 300)
            break
        // The comparison of a key, then its scan dialog with the demo's synthetic camera, which
        // shows a code; it is read in the decoder process (`keysScan`), or the dialog itself
        // (`keysScanOpen`, which keeps the camera picture on screen).
        case "keysScan":
        case "keysScanOpen":
            Pgp.seedDemo()
            window.openKeys()
            later2.run(() => {
                window.keysViewItem.showVerify("")
                later2.run(() => {
                    let dlg = null
                    reporter.eachObject(window, o => { if (o.objectName === "qrScanDialog") dlg = o })
                    // The demo code is a key code: a dialog that wants another kind stays open.
                    if (dlg && name === "keysScanOpen")
                        dlg.wanted = ["mls"]
                    if (dlg)
                        dlg.openCamera()
                }, 400)
            }, 300)
            break
        case "bookmarks": window.openBookmarks(); break
        // Pictures of the website (docs/gui-contract.md): the menu of a message, a reply, the emoji
        // picker, the mention list, the agenda, the end of the call settings.
        case "messageList": later2.run(() => window.pane0.jumpToMessage("m1-6"), 500); break
        case "messageMenu":
            later2.run(() => {
                window.pane0.jumpToMessage("m1-2")
                later2.run(() => window.pane0.openMenu(bubbleOf("m1-2"), 60, 20), 500)
            }, 400)
            break
        case "reply":
            later2.run(() => {
                window.pane0.jumpToMessage("m1-2")
                later2.run(() => window.pane0.replyTo(bubbleOf("m1-2")), 500)
            }, 400)
            break
        case "emoji":
            later2.run(() => {
                reporter.eachObject(window, o => {
                    if (o.tip === App.tr("composer-emoji", App.revision) && o.visible)
                        o.clicked()
                })
            }, 500)
            break
        case "mention":
            window.pane0.composerItem.setText(hook.shot.mention)
            window.pane0.composerItem.input.cursorPosition = hook.shot.mention.length
            break
        case "calendarAgenda":
            window.openCalendar()
            later2.run(() => {
                reporter.eachObject(window, o => {
                    if (typeof o.setMode === "function" && o.spanDays !== undefined)
                        o.setMode("agenda")
                })
            }, 500)
            break
        case "settingsCallsEnd":
            window.openSettings("calls")
            later2.run(() => scrollTo(""), 500)
            break
        case "replyLater": window.openReplyLater(); break
        case "mentions": window.openMentions(); break
        case "searchFilters": searchFilters(); break
        case "conversationsEnd": window.sidebarItem.conversationList.scrollToEnd(); break
        case "conversationSearch": conversationSearch(); break
        case "muteList": muteList(); break
        case "voiceCard": voiceCard(); break
        case "voiceRecord": voiceRecord(); break
        // The recording, then the window minimised and shown again: the bar shows it paused.
        case "voicePaused": voicePaused(); break
        default:
            if (name.startsWith("wizard:")) {
                window.openSetupWizard()
                window.wizardItem.step = Math.max(0, window.wizardItem.steps.indexOf(name.slice(7)))
            } else if (name.startsWith("settings:")) {
                window.openSettings(name.slice(9))
                // The network page ends with the list of ways: show it, from the proxy heading on
                // (the end alone cut the heading where the tabs take two rows, as in German).
                if (name === "settings:network")
                    later2.run(() => scrollTo("netProxyTitle"), 500)
            }
        }
    }

    // The delegate of the message `id` in the open conversation (it must be on screen).
    function bubbleOf(id) {
        let found = null
        for (const k of Array.from(window.pane0.messageList.contentItem.children))
            if (k.msgId === id)
                found = k
        return found
    }
    // A picture of a draft must not show the note of an isolated run (no key store for drafts).
    Timer {
        interval: 50
        repeat: true
        running: hook.spec !== null
        onTriggered: if (Messaging.draftsStatus !== "stored") Messaging.draftsStatus = "stored"
    }
    // The demo pictures of the website: what each view needs besides opening a dialog. The
    // conversations are the ones of the demo accounts (core/demo.rs: c1 has the pins, files, a
    // voice message and an "@ me", c2 a poll, c4 a thread).
    // Which conversation a view needs when none was chosen.
    readonly property var viewChats: ({ errorDemo: "c1", formatBar: "c1", pollCreate: "c2", pinned: "c1", thread: "c4", chatThread: "c4", pollCard: "c2", threadCard: "c4", mentions: "c1",
        voiceCard: "c1", voiceRecord: "c1", voicePaused: "c1", gallery: "c1", viewer: "c1", messageList: "c1", messageMenu: "c1", reply: "c1", emoji: "c1", mention: "c1",
        callActive: "c1", callSharing: "c1" })
    // The texts of the pictures, per language (the demo data itself is English and German).
    readonly property var shotTexts: ({
        en: { draft: "**Release** moves to <u>Friday</u>, ~~Thursday~~ is out.\n- tag the build\n- {color:green}announce{/color} it",
              question: "Where do we go for lunch?", answers: ["Soup", "Pizza"], search: "notes", mention: "Hello @Br" },
        de: { draft: "**Release** wird auf <u>Freitag</u> verschoben, ~~Donnerstag~~ entfällt.\n- Build taggen\n- {color:green}ankündigen{/color}",
              question: "Wohin gehen wir zum Mittagessen?", answers: ["Suppe", "Pizza"], search: "notes", mention: "Hallo @Br" },
        fr: { draft: "**Release** passe à <u>vendredi</u>, ~~jeudi~~ est annulé.\n- étiqueter le build\n- {color:green}annoncer{/color}",
              question: "Où va-t-on déjeuner ?", answers: ["Soupe", "Pizza"], search: "notes", mention: "Salut @Br" }
    })
    readonly property var shot: shotTexts[App.language] || shotTexts.en
    // The demo fails nothing by itself; a poll without a question is refused by the core, which shows
    // the error bar with its next step and details (a picture of the real window).
    function errorDemo() {
        later2.run(() => Convo.pollCreate(App.currentAccountId, App.currentConvId, "", JSON.stringify(["a", "b"]), false), 300)
    }
    function formatBar() {
        App.setUi("formatBar", "true")
        const c = window.pane0.composerItem
        c.setText(hook.spec.draft || hook.shot.draft)
        c.previewOn = true
    }
    function pollCreate() {
        const d = window.pane0.pollAsk
        d.ask(App.currentAccountId, App.currentConvId)
        // The dialog empties its fields when it opens.
        later2.run(() => {
            d.questionField.text = hook.shot.question
            d.setAnswer(0, hook.shot.answers[0])
            d.setAnswer(1, hook.shot.answers[1])
        }, 300)
    }
    function searchFilters() {
        const r = window.sidebarItem
        r.searchField.text = hook.shot.search
        const f = r.searchResults.filters
        f.expanded = true
        f.range = "month"
        f.sender = "Demo"
    }
    // The title search with the services asked: the first word of the last loaded title.
    function conversationSearch() {
        const r = window.sidebarItem
        const l = r.conversationList
        r.searchField.text = l.titleAt(l.shown - 1).split(" ")[0]
        later2.run(() => App.searchConversationsOnServer(r.searchField.text), 500)
    }
    function muteList() {
        for (const id of ["c3", "c5"])
            Comfort.muteChat(hook.accountAt(0), id, "forever")
        window.openSettings("notifications")
        later2.run(() => scrollTo("muteList"), 500)
    }
    // The settings page that is shown: its list scrolled to the item `name` (the end when empty).
    function scrollTo(name) {
        let target = null
        reporter.eachObject(window, o => {
            if (name !== "" && o.objectName === name && o.visible && o.height > 0)
                target = o
        })
        reporter.eachObject(window, o => {
            if (typeof o.contentY === "number" && o.visible && o.contentHeight > o.height + 20 && o.height > 200) {
                if (name === "")
                    o.contentY = o.contentHeight - o.height
                else if (target && target.parent)
                    o.contentY = Math.max(0, Math.min(o.contentHeight - o.height, target.mapToItem(o.contentItem, 0, 0).y - Theme.s3))
            }
        })
    }
    function voiceCard() {
        const v = window.pane0
        later2.run(() => {
            v.jumpToMessage("m1-9")
            const key = Media.fileKey(App.currentAccountId, App.currentConvId, "m1-9", "demo-voice")
            Media.loadVoice(App.currentAccountId, App.currentConvId, "m1-9", "demo-voice")
            later2.run(() => Media.play(key, 0), 300)
        }, 400)
    }
    function voiceRecord() {
        later2.run(() => {
            const r = window.pane0.composerItem.recorderItem
            r.consented = true
            r.start()
        }, 300)
    }
    function voicePaused() {
        voiceRecord()
        later3.run(() => {
            window.showMinimized()
            later3.run(() => window.showNormal(), 200)
        }, 700)
    }
    Timer {
        id: later3
        property var action: null
        function run(fn, ms) {
            action = fn
            interval = ms
            restart()
        }
        onTriggered: hook.step(action)
    }
    // A delayed step of a view. The picture or report is taken a full `save` interval after the
    // last step, not at a fixed time after the view opened: a stalled event loop (a loaded
    // machine) ran the steps late and the report came before them.
    function step(fn) {
        if (fn)
            fn()
        if (save.running)
            save.restart()
    }
    // Runs `fn` after `ms` (one at a time: the views need one such step).
    Timer {
        id: later2
        property var action: null
        function run(fn, ms) {
            action = fn
            interval = ms
            restart()
        }
        onTriggered: hook.step(action)
    }
    UiReport {
        id: reporter
        window: hook.window
        overlay: hook.overlayItem
    }

    Timer {
        interval: hook.spec ? hook.spec.delay : 1500
        running: hook.spec !== null
        onTriggered: {
            hook.window.width = hook.spec.width
            hook.window.height = hook.spec.height
            if (hook.spec.signIn) {
                const backends = JSON.parse(App.backendsJson || "[]")
                if (backends.length > 0)
                    App.beginSignIn(backends[0].id, hook.spec.signIn, true, "")
            }
            if (hook.spec.area !== null && hook.spec.area !== undefined)
                App.selectArea(AreasModel.idAt(hook.spec.area))
            later.start()
        }
    }
    // The model follows the area a moment after `selectArea`: select the conversation then.
    Timer {
        id: later
        interval: 400
        onTriggered: {
            const chat = hook.spec.chatConv ? [hook.accountAt(hook.spec.chatAccount), hook.spec.chatConv]
                : hook.spec.open === null && hook.viewChats[hook.spec.view] ? [hook.accountAt(0), hook.viewChats[hook.spec.view]] : null
            if (chat) {
                App.selectConversation(chat[0], chat[1])
                hook.window.chatOpen = true
            } else if (hook.spec.open !== null && hook.spec.open !== undefined && hook.spec.open < convs.items.count) {
                const row = convs.items.get(hook.spec.open).model
                App.selectConversation(row.accountId, row.convId)
                hook.window.chatOpen = true
            }
            // The split view: the n-th conversation in the second pane.
            if (hook.spec.split !== null && hook.spec.split !== undefined && hook.spec.split < convs.items.count) {
                const row2 = convs.items.get(hook.spec.split).model
                App.selectSecond(row2.accountId, row2.convId)
            }
            view.start()
        }
    }
    // The text of a demo picture of the composer (`--draft`), for every view.
    function putDraft() {
        if (hook.spec.draft && hook.spec.view !== "formatBar" && App.currentKey !== "")
            window.pane0.composerItem.setText(hook.spec.draft)
    }
    // The selection reaches `App.current*` a moment later; the security view reads it.
    Timer {
        id: view
        interval: 300
        onTriggered: {
            if (hook.spec.view)
                hook.openView(hook.spec.view, hook.accountAt(hook.spec.account))
            hook.putDraft()
            save.start()
        }
    }
    // Popups live in the window's overlay, a sibling of the content that cannot be
    // grabbed directly (its root has no QML engine). The content and a copy of the
    // overlay are grabbed apart and put on top of each other for the final picture.
    readonly property Item overlayItem: {
        let r = window.contentItem
        while (r.parent)
            r = r.parent
        return Array.from(r.children).find(c => String(c).startsWith("QQuickOverlay")) || null
    }
    ShaderEffectSource {
        id: overlayCopy
        sourceItem: hook.overlayItem
        width: window.width
        height: window.height
        // At a scale factor Qt draws the overlay this much too high into the copy (measured with
        // Qt 6.12 at 1, 1.5 and 2); without the shift the popups slide out of the picture.
        sourceRect: Qt.rect(0, -(1 - 1 / Screen.devicePixelRatio) * height, width, height)
    }
    Item {
        id: composite
        width: window.width
        height: window.height
        // Drawn at the window's size: at a scale factor the grabs have more pixels than that.
        Image { id: base; cache: false; anchors.fill: parent }
        Image { id: popups; cache: false; anchors.fill: parent }
    }
    Timer {
        id: save
        // A picture of a large file or of a call window needs a moment to load.
        interval: hook.spec && (hook.spec.view === "callActive" || hook.spec.view === "callSharing" || hook.spec.view === "callRinging") ? 3500
            : hook.spec && hook.spec.view === "viewer" ? 6000 : hook.spec && hook.spec.view === "voicePaused" ? 2000
                : hook.spec && String(hook.spec.view).indexOf("keysScan") === 0 ? 3500 : 1200
        onTriggered: {
            if (hook.spec.report) {
                reporter.run(!hook.spec.view)
                return
            }
            // A chat window of its own is saved by itself, the main window is not in the picture.
            // The ring and the window of a call are windows of their own, like a chat window.
            const callItem = hook.spec.view === "callActive" || hook.spec.view === "callSharing" ? window.callWindowItem()
                : hook.spec.view === "callRinging" ? window.ringWindowItem() : null
            if (callItem) {
                callItem.grabToImage(result => {
                    result.saveToFile(hook.spec.path)
                    Qt.quit()
                })
                return
            }
            // The setup assistant covers the window: it is saved by itself.
            if (String(hook.spec.view).startsWith("wizard")) {
                window.wizardItem.grabToImage(result => {
                    result.saveToFile(hook.spec.path)
                    Qt.quit()
                })
                return
            }
            const chat = hook.spec.view === "chatWindow" || hook.spec.view === "chatThread" ? window.chatWindowAt(0) : null
            if (chat) {
                chat.contentItem.children[0].grabToImage(result => {
                    result.saveToFile(hook.spec.path)
                    Qt.quit()
                })
                return
            }
            hook.grabMain()
        }
    }
    function grabMain() {
        window.contentItem.children[0].grabToImage(content => {
            overlayCopy.grabToImage(overlay => {
                base.source = content.url
                popups.source = overlay.url
                compose.start()
            })
        })
    }
    Timer {
        id: compose
        interval: 200
        onTriggered: composite.grabToImage(result => {
            result.saveToFile(hook.spec.path)
            Qt.quit()
        })
    }
}
