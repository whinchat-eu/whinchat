import QtQuick
import eu.whinchat.app
import "CallUtil.js" as CallUtil

// The windows of the calls that run (one CallWindow each): a window opens when a call is
// started or answered and goes when the call is over and its message was read or timed out.
Item {
    id: root
    visible: false
    readonly property alias instances: windows
    readonly property int count: rows.count

    // The camera of calls follows the windows that show it (docs/device-privacy.md): while no call
    // window is on screen (all minimised, hidden or gone) it stops, and it comes back when one is
    // shown again. The main window does not count: it does not show the camera of a call.
    property int windowsRevision: 0
    readonly property bool cameraShown: {
        root.windowsRevision
        for (let i = 0; i < windows.count; i++) {
            const w = windows.objectAt(i)
            if (w && w.visible && w.visibility !== Window.Minimized && w.visibility !== Window.Hidden)
                return true
        }
        return false
    }
    onCameraShownChanged: CallDevices.setCallWindowHidden(!cameraShown)

    ListModel { id: rows }
    Connections {
        target: Calls
        function onCallsJsonChanged() { root.sync() }
    }
    Component.onCompleted: {
        sync()
        CallDevices.setCallWindowHidden(!cameraShown)
    }

    function has(account, call) {
        for (let i = 0; i < rows.count; i++)
            if (rows.get(i).account === account && rows.get(i).callId === call)
                return true
        return false
    }
    function sync() {
        for (const c of Util.parse(Calls.callsJson)) {
            if (CallUtil.hasWindow(c.state) && !has(c.account, c.call))
                rows.append({ account: c.account, callId: c.call })
        }
    }
    function drop(account, call) {
        for (let i = rows.count - 1; i >= 0; i--)
            if (rows.get(i).account === account && rows.get(i).callId === call)
                rows.remove(i)
    }
    // The window of a call, or null.
    function windowOf(account, call) {
        for (let i = 0; i < windows.count; i++) {
            const w = windows.objectAt(i)
            if (w && w.account === account && w.callId === call)
                return w
        }
        return null
    }
    // Brings the window of a call to the front (a click on the call in the list).
    function raiseCall(account, call) {
        const w = windowOf(account, call)
        if (w) {
            w.mini = false
            w.show()
            w.raise()
            w.requestActivate()
        }
    }

    Instantiator {
        id: windows
        model: rows
        onObjectAdded: root.windowsRevision++
        onObjectRemoved: root.windowsRevision++
        delegate: CallWindow {
            onFinished: root.drop(account, callId)
        }
    }
}
