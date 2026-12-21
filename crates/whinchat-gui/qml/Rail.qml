import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Narrow bar on the left: "All" and the user's areas, with unread badges. Choosing
// one filters the shared conversation list. Areas are added here (+) and renamed or
// deleted from their context menu (right click, long press or the menu key) or in
// the settings.
Rectangle {
    id: root
    property bool compact: false
    // The calendar button was used (it is there when an account offers a calendar).
    signal calendarRequested
    // The contacts button was used.
    signal contactsRequested
    function focusFirst() {
        allItem.forceActiveFocus()
    }
    function closePopups() {
        areaMenu.close()
        pauseMenu.close()
        dialogs.close()
    }

    color: Theme.rail
    Accessible.role: Accessible.Pane
    Accessible.name: App.tr("a11y-region-areas", App.revision)

    ColumnLayout {
        anchors.fill: parent
        anchors.topMargin: Theme.s3
        anchors.bottomMargin: Theme.s3
        anchors.leftMargin: Theme.s1
        anchors.rightMargin: Theme.s1
        spacing: Theme.s1

        Flickable {
            Layout.fillWidth: true
            Layout.fillHeight: true
            contentHeight: items.implicitHeight
            topMargin: Theme.s2   // room for the badge above the first tile
            clip: true
            boundsBehavior: Flickable.StopAtBounds
            Column {
                id: items
                width: parent.width
                spacing: Theme.s1
                RailItem {
                    id: allItem
                    width: parent.width
                    compact: root.compact
                    glyph: "chat-circle-dots"
                    label: App.tr("rail-all", App.revision)
                    unread: App.allUnread
                    selected: App.currentArea === ""
                    onClicked: App.selectArea("")
                }
                Repeater {
                    model: AreasModel
                    delegate: RailItem {
                        required property string areaId
                        required property string name
                        required property int unread
                        width: items.width
                        compact: root.compact
                        label: name
                        selected: App.currentArea === areaId
                        onClicked: App.selectArea(areaId)
                        onContextRequested: {
                            areaMenu.areaId = areaId
                            areaMenu.areaName = name
                            areaMenu.popup()
                        }
                    }
                }
            }
        }
        IconButton {
            glyph: "plus"
            tip: App.tr("rail-add-area", App.revision)
            night: true
            Layout.alignment: Qt.AlignHCenter
            onClicked: dialogs.add()
        }
        IconButton {
            visible: Calendar.available
            glyph: "calendar-blank"
            tip: App.tr("calendar-open", App.revision)
            night: true
            Layout.alignment: Qt.AlignHCenter
            onClicked: root.calendarRequested()
        }
        IconButton {
            glyph: "users-three"
            tip: App.tr("contacts-open", App.revision)
            night: true
            Layout.alignment: Qt.AlignHCenter
            onClicked: root.contactsRequested()
        }
        // The pause of the notifications; lit while it lasts.
        IconButton {
            glyph: "bell-slash"
            tip: Notifications.pausedUntilMs > 0
                ? App.trArgs("notify-paused-until", JSON.stringify({ time: Qt.formatTime(new Date(Notifications.pausedUntilMs), Locale.ShortFormat) }), App.revision)
                : App.tr("notify-pause", App.revision)
            night: true
            iconColor: Notifications.pausedUntilMs > 0 ? Theme.accent : Theme.sidebarText
            Layout.alignment: Qt.AlignHCenter
            onClicked: pauseMenu.popup()
        }
    }
    PauseMenu {
        id: pauseMenu
    }

    Menu {
        id: areaMenu
        property string areaId
        property string areaName
        background: Rectangle {
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
        }
        MenuItem {
            text: App.tr("area-rename", App.revision)
            onTriggered: dialogs.rename(areaMenu.areaId, areaMenu.areaName)
        }
        MenuItem {
            text: App.tr("area-delete", App.revision)
            onTriggered: dialogs.remove(areaMenu.areaId, areaMenu.areaName)
        }
    }
    AreaDialogs {
        id: dialogs
    }
}
