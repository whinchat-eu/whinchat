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
        case "callList": window.openCallList(); break
        // A call to the open conversation, answered by the demo's scripted peer; the picture is
        // taken when the call is running (the longer wait is in `save`).
        case "callActive":
            if (App.currentKey !== "")
                Calls.start(App.currentAccountId, App.currentConvId, "video")
            break
        case "chatWindow": window.openInWindow(App.currentAccountId, App.currentConvId); break
        case "gallery": window.openMediaGallery(); break
        case "viewer": window.openMediaViewer(); break
        default:
            if (name.startsWith("settings:"))
                window.openSettings(name.slice(9))
        }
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
            if (hook.spec.open !== null && hook.spec.open !== undefined && hook.spec.open < convs.items.count) {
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
    // The selection reaches `App.current*` a moment later; the security view reads it.
    Timer {
        id: view
        interval: 300
        onTriggered: {
            if (hook.spec.view)
                hook.openView(hook.spec.view, hook.accountAt(hook.spec.account))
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
    }
    Item {
        id: composite
        width: window.width
        height: window.height
        Image { id: base; cache: false }
        Image { id: popups; cache: false }
    }
    Timer {
        id: save
        interval: hook.spec && (hook.spec.view === "callActive" || hook.spec.view === "callRinging") ? 3500 : 800
        onTriggered: {
            // A chat window of its own is saved by itself, the main window is not in the picture.
            // The ring and the window of a call are windows of their own, like a chat window.
            const callItem = hook.spec.view === "callActive" ? window.callWindowItem()
                : hook.spec.view === "callRinging" ? window.ringWindowItem() : null
            if (callItem) {
                callItem.grabToImage(result => {
                    result.saveToFile(hook.spec.path)
                    Qt.quit()
                })
                return
            }
            const chat = hook.spec.view === "chatWindow" ? window.chatWindowAt(0) : null
            if (chat) {
                chat.messages.grabToImage(result => {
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
