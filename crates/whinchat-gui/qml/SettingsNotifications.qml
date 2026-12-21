import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Notifications: the manual pause, settings per area (on or off, no message text, weekly
// do-not-disturb times) and the tray. The desktop shows the notifications; nothing here
// touches the network.
SettingsPage {
    id: root
    title: App.tr("settings-page-notifications", App.revision)

    readonly property var prefs: {
        try {
            return JSON.parse(Notifications.prefsJson)
        } catch (e) {
            return { all: { enabled: true, hideContent: false, schedule: [] }, areas: [] }
        }
    }
    readonly property bool paused: Notifications.pausedUntilMs > 0
    readonly property var recorded: {
        try {
            return JSON.parse(Notifications.recordedJson || "null")
        } catch (e) {
            return null
        }
    }

    Txt {
        text: App.tr("notify-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }

    Rectangle {
        Layout.fillWidth: true
        implicitHeight: pause.implicitHeight + 2 * Theme.s3
        radius: Theme.radiusM
        color: Theme.card
        border.color: root.paused ? Theme.accent : Theme.line
        ColumnLayout {
            id: pause
            anchors.fill: parent
            anchors.margins: Theme.s3
            spacing: Theme.s2
            Txt {
                text: root.paused
                    ? App.trArgs("notify-paused-until", JSON.stringify({ time: Qt.formatTime(new Date(Notifications.pausedUntilMs), Locale.ShortFormat) }), App.revision)
                    : App.tr("notify-pause", App.revision)
                font.bold: true
                Layout.fillWidth: true
                Accessible.role: Accessible.Heading
            }
            Flow {
                Layout.fillWidth: true
                spacing: Theme.s2
                AppButton {
                    text: App.tr("notify-pause-30m", App.revision)
                    onClicked: Notifications.pause("30m")
                }
                AppButton {
                    text: App.tr("notify-pause-1h", App.revision)
                    onClicked: Notifications.pause("1h")
                }
                AppButton {
                    text: App.tr("notify-pause-tomorrow", App.revision)
                    onClicked: Notifications.pause("tomorrow")
                }
                AppButton {
                    visible: root.paused
                    kind: "primary"
                    text: App.tr("notify-pause-off", App.revision)
                    onClicked: Notifications.pause("off")
                }
            }
        }
    }

    NotifyAreaCard {
        Layout.fillWidth: true
        areaId: ""
        areaName: App.tr("notify-area-all", App.revision)
        prefs: root.prefs
    }
    Repeater {
        model: AreasModel
        delegate: NotifyAreaCard {
            required property var model
            Layout.fillWidth: true
            areaId: model.areaId
            areaName: model.name
            prefs: root.prefs
        }
    }

    MuteList {
        Layout.fillWidth: true
    }

    Txt {
        text: App.tr("notify-tray-title", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        Accessible.role: Accessible.Heading
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("notify-close-to-tray", App.revision)
        hint: App.tr("notify-close-to-tray-hint", App.revision)
        value: Notifications.closeToTray
        onToggledTo: on => Notifications.setCloseToTray(on)
    }
    Txt {
        visible: !Notifications.trayAvailable
        text: App.tr("notify-tray-missing", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }

    // The demo shows no notification on the desktop; they are listed here.
    ColumnLayout {
        visible: root.recorded !== null
        spacing: Theme.s2
        Layout.fillWidth: true
        Txt {
            text: App.tr("notify-debug-title", App.revision)
            font.bold: true
            font.pixelSize: Theme.fontLarge
            Layout.fillWidth: true
            Layout.topMargin: Theme.s2
            Accessible.role: Accessible.Heading
        }
        Txt {
            text: App.tr("notify-debug-hint", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Txt {
            visible: root.recorded !== null && root.recorded.length === 0
            text: App.tr("notify-debug-empty", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Repeater {
            model: root.recorded || []
            delegate: Rectangle {
                id: item
                required property var modelData
                Layout.fillWidth: true
                implicitHeight: lines.implicitHeight + 2 * Theme.s2
                radius: Theme.radiusM
                color: Theme.card
                border.color: Theme.line
                Column {
                    id: lines
                    anchors.fill: parent
                    anchors.margins: Theme.s2
                    Txt {
                        width: parent.width
                        text: item.modelData.title
                        font.bold: true
                    }
                    Txt {
                        width: parent.width
                        text: item.modelData.body
                        color: Theme.muted
                    }
                }
            }
        }
    }
}
