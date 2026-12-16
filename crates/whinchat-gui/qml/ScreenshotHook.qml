import QtQuick
import QtQml.Models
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
        case "accountSettings": window.openSettings("accounts", accountId); break
        case "dataSheet": window.openSettings("privacy", accountId); break
        case "trafficLog": window.openSettings("connections"); break
        case "security":
            if (App.currentKey !== "")
                window.openSecurity(App.currentAccountId, App.currentConvId, App.currentTitle)
            else
                window.openSecurity(accountId, "", "")
            break
        case "addAccount": window.openAddAccount(); break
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
            if (hook.spec.open !== null && hook.spec.open !== undefined && hook.spec.open < convs.items.count) {
                const row = convs.items.get(hook.spec.open).model
                App.selectConversation(row.accountId, row.convId)
                hook.window.chatOpen = true
            }
            if (hook.spec.view)
                hook.openView(hook.spec.view, hook.accountAt(hook.spec.account))
            save.start()
        }
    }
    Timer {
        id: save
        interval: 800
        onTriggered: hook.window.contentItem.children[0].grabToImage(result => {
            result.saveToFile(hook.spec.path)
            Qt.quit()
        })
    }
}
