import QtQuick
import eu.whinchat.app

// Test hook of `--screenshot`: opens a conversation, saves the window to a
// file and quits. Inactive in normal runs.
Item {
    id: hook

    required property var window
    readonly property var spec: App.screenshotSpec ? JSON.parse(App.screenshotSpec) : null

    function conversations() {
        return JSON.parse(App.conversationsJson || "[]")
    }

    Timer {
        interval: hook.spec ? hook.spec.delay : 1500
        running: hook.spec !== null
        onTriggered: {
            hook.window.width = hook.spec.width
            hook.window.height = hook.spec.height
            if (hook.spec.signIn)
                App.beginSignIn(hook.spec.signIn, true)
            const list = hook.conversations()
            if (hook.spec.open !== null && hook.spec.open < list.length) {
                App.selectConversation(list[hook.spec.open].id)
                hook.window.chatOpen = true
            }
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
