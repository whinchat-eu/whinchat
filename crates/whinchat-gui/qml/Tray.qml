import QtQuick
import Qt.labs.platform as Platform
import eu.whinchat.app

// The tray icon: a StatusNotifierItem through Qt (Qt Labs Platform, part of Qt Declarative,
// no library besides what Qt brings). It shows the number of unread messages in the icon,
// opens the window and offers the pause of the notifications and Quit. Loaded by Main.qml
// through a Loader: where the module or a tray is missing nothing else is affected.
Item {
    id: root
    Platform.SystemTrayIcon {
        id: tray
        visible: true
        icon.name: Notifications.trayIcon === "" ? "eu.whinchat.Whinchat" : ""
        icon.source: Notifications.trayIcon !== "" ? Notifications.trayIcon : Qt.resolvedUrl("assets/brand/whinchat-icon-dark.svg")
        tooltip: Notifications.unread > 0
            ? App.trArgs("tray-tooltip-unread", JSON.stringify({ n: Notifications.unread }), App.revision)
            : App.tr("tray-tooltip", App.revision)
        onActivated: reason => {
            if (reason === Platform.SystemTrayIcon.Trigger)
                Notifications.showWindow()
        }
        menu: Platform.Menu {
            Platform.MenuItem {
                text: App.tr("tray-open", App.revision)
                onTriggered: Notifications.showWindow()
            }
            Platform.Menu {
                title: App.tr("tray-pause", App.revision)
                Platform.MenuItem {
                    text: App.tr("notify-pause-30m", App.revision)
                    onTriggered: Notifications.pause("30m")
                }
                Platform.MenuItem {
                    text: App.tr("notify-pause-1h", App.revision)
                    onTriggered: Notifications.pause("1h")
                }
                Platform.MenuItem {
                    text: App.tr("notify-pause-tomorrow", App.revision)
                    onTriggered: Notifications.pause("tomorrow")
                }
                Platform.MenuItem {
                    visible: Notifications.pausedUntilMs > 0
                    text: App.tr("notify-pause-off", App.revision)
                    onTriggered: Notifications.pause("off")
                }
            }
            Platform.MenuSeparator {}
            Platform.MenuItem {
                text: App.tr("tray-quit", App.revision)
                onTriggered: Qt.quit()
            }
        }
    }
    Component.onCompleted: Notifications.reportTray(tray.available)
}
