import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// The manual pause of the notifications: 30 minutes, 1 hour, until tomorrow morning, or
// resume. Used by the rail; the tray menu and the settings offer the same choices.
AppMenu {
    id: root
    readonly property bool paused: Notifications.pausedUntilMs > 0
    background: Rectangle {
        implicitWidth: Theme.px(240)
        radius: Theme.radiusM
        color: Theme.card
        border.color: Theme.line
    }
    MenuItem {
        text: App.tr("notify-pause-30m", App.revision)
        onTriggered: Notifications.pause("30m")
    }
    MenuItem {
        text: App.tr("notify-pause-1h", App.revision)
        onTriggered: Notifications.pause("1h")
    }
    MenuItem {
        text: App.tr("notify-pause-tomorrow", App.revision)
        onTriggered: Notifications.pause("tomorrow")
    }
    MenuItem {
        visible: root.paused
        height: visible ? implicitHeight : 0
        text: App.tr("notify-pause-off", App.revision)
        onTriggered: Notifications.pause("off")
    }
}
