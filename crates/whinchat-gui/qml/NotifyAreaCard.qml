import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The notification settings of one area ("All" has areaId ""): on or off, no message text,
// and the do-not-disturb times. An area without settings of its own follows "All"; changing
// anything gives it its own, "Follow All again" takes them back.
Rectangle {
    id: root
    property string areaId
    property string areaName
    property var prefs: ({ all: { enabled: true, hideContent: false, schedule: [] }, areas: [] })

    readonly property var own: areaId === "" ? null : (prefs.areas.find(a => a.id === areaId) || null)
    readonly property var shown: areaId === "" ? prefs.all : (own || prefs.all)

    implicitHeight: col.implicitHeight + 2 * Theme.s3
    radius: Theme.radiusM
    color: Theme.card
    border.color: Theme.line

    ColumnLayout {
        id: col
        anchors.fill: parent
        anchors.margins: Theme.s3
        spacing: Theme.s2
        RowLayout {
            spacing: Theme.s2
            Layout.fillWidth: true
            ColumnLayout {
                spacing: 0
                Layout.fillWidth: true
                Txt {
                    text: root.areaName
                    font.bold: true
                    font.pixelSize: Theme.fontLarge
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                    Accessible.role: Accessible.Heading
                }
                Txt {
                    text: root.areaId === "" ? App.tr("notify-area-all-hint", App.revision)
                        : root.own === null ? App.tr("notify-follows-all", App.revision) : ""
                    visible: text !== ""
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
            }
            AppButton {
                visible: root.own !== null
                text: App.tr("notify-reset-area", App.revision)
                onClicked: Notifications.resetArea(root.areaId)
            }
        }
        SwitchRow {
            Layout.fillWidth: true
            label: App.tr("notify-enabled", App.revision)
            value: root.shown.enabled
            onToggledTo: on => Notifications.setEnabled(root.areaId, on)
        }
        SwitchRow {
            Layout.fillWidth: true
            label: App.tr("notify-hide-content", App.revision)
            hint: App.tr("notify-hide-content-hint", App.revision)
            value: root.shown.hideContent || App.notificationHideContent
            enabled: !App.notificationHideContent
            onToggledTo: on => Notifications.setHideContent(root.areaId, on)
        }
        Txt {
            text: App.tr("notify-schedule", App.revision)
            font.bold: true
            Layout.fillWidth: true
            Layout.topMargin: Theme.s1
            Accessible.role: Accessible.Heading
        }
        Txt {
            text: App.tr("notify-schedule-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        ScheduleEditor {
            Layout.fillWidth: true
            areaId: root.areaId
            rules: root.shown.schedule
        }
    }
}
