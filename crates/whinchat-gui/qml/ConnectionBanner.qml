import QtQuick
import eu.whinchat.app

// Shown while the connection is not "connected": what it is, what to do, and the state as the
// technical detail.
ProblemNotice {
    objectName: "connectionBanner"
    readonly property bool offline: App.connection === "offline"

    visible: App.connection === "reconnecting" || offline
    tone: "warn"
    dismissible: false
    message: App.tr(offline ? "connection-offline" : "connection-reconnecting", App.revision)
    next: App.tr(offline ? "connection-next-offline" : "connection-next-reconnecting", App.revision)
    detail: "connection=" + App.connection
}
