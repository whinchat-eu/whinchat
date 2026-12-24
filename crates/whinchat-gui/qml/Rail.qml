import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Narrow bar on the left: "All" and the user's areas, with unread badges. Choosing
// one filters the shared conversation list. Areas are added here (+) and renamed or
// deleted from their context menu (right click, long press or the menu key) or in
// the settings. The gear at the bottom opens the settings.
Rectangle {
    id: root
    property bool compact: false
    // The calendar button was used (it is there when an account offers a calendar).
    signal calendarRequested
    // The contacts button was used.
    signal contactsRequested
    // The reply-later list and the bookmarks were asked for.
    signal laterRequested
    signal bookmarksRequested
    // The "@ me" list was asked for.
    signal mentionsRequested
    // The call list was asked for.
    signal callsRequested
    // "Mark all as read" of an area (`""`: all areas); the window asks first.
    signal markAllReadRequested(string accountId, string areaId, string spaceId, string name)
    signal settingsRequested
    // The help button (F1) was used.
    signal helpRequested
    function focusFirst() {
        allItem.forceActiveFocus()
    }
    function closePopups() {
        areaMenu.close()
        pauseMenu.close()
        dialogs.close()
    }

    // Some account can call (the button of the call list is shown).
    readonly property bool canCall: {
        const caps = Util.parseObject(Messaging.capsJson) || ({})
        const rules = Util.parseObject(Calls.rulesJson) || ({})
        return rules.callsAllowed !== false && Object.keys(caps).some(k => caps[k].callAudio === true)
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
                    onContextRequested: {
                        areaMenu.areaId = ""
                        areaMenu.areaName = label
                        areaMenu.popup(allItem, Theme.s4, allItem.height / 2)
                    }
                }
                Repeater {
                    model: AreasModel
                    delegate: RailItem {
                        id: areaItem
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
                            if (activeFocus)
                                areaMenu.popup(areaItem, Theme.s4, areaItem.height / 2)
                            else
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
        // Reply later: the badge counts the reminders that are due.
        Item {
            Layout.alignment: Qt.AlignHCenter
            implicitWidth: laterButton.implicitWidth
            implicitHeight: laterButton.implicitHeight
            IconButton {
                id: laterButton
                glyph: "clock"
                tip: Quick.dueCount > 0 ? App.trArgs("later-rail-due", JSON.stringify({ n: Quick.dueCount }), App.revision) : App.tr("later-rail", App.revision)
                night: true
                iconColor: Quick.dueCount > 0 ? Theme.accent : Theme.sidebarText
                onClicked: root.laterRequested()
            }
            Rectangle {
                visible: Quick.dueCount > 0
                x: parent.width - width
                y: 0
                height: Theme.px(16)
                width: Math.max(height, dueText.implicitWidth + Theme.s1)
                radius: height / 2
                color: Theme.accent
                Accessible.ignored: true
                Txt {
                    id: dueText
                    anchors.centerIn: parent
                    text: Quick.dueCount > 9 ? "9+" : String(Quick.dueCount)
                    color: Theme.accentText
                    font.bold: true
                    font.pixelSize: Theme.px(10)
                    wrapMode: Text.NoWrap
                }
            }
        }
        // "@ me": the badge counts the unseen mentions in conversations that are not muted.
        Item {
            Layout.alignment: Qt.AlignHCenter
            implicitWidth: mentionsButton.implicitWidth
            implicitHeight: mentionsButton.implicitHeight
            IconButton {
                id: mentionsButton
                objectName: "mentionsButton"
                glyph: "at"
                tip: Convo.mentionsCount > 0 ? App.trArgs("mentions-rail-unseen", JSON.stringify({ n: Convo.mentionsCount }), App.revision) : App.tr("mentions-rail", App.revision)
                night: true
                iconColor: Convo.mentionsCount > 0 ? Theme.accent : Theme.sidebarText
                onClicked: root.mentionsRequested()
            }
            Rectangle {
                objectName: "mentionsBadge"
                visible: Convo.mentionsCount > 0
                x: parent.width - width
                y: 0
                height: Theme.px(16)
                width: Math.max(height, mentionsBadgeText.implicitWidth + Theme.s1)
                radius: height / 2
                color: Theme.accent
                Accessible.ignored: true
                Txt {
                    id: mentionsBadgeText
                    anchors.centerIn: parent
                    text: Convo.mentionsCount > 9 ? "9+" : String(Convo.mentionsCount)
                    color: Theme.accentText
                    font.bold: true
                    font.pixelSize: Theme.px(10)
                    wrapMode: Text.NoWrap
                }
            }
        }
        // Calls: the badge counts the missed calls nobody has looked at; the button is there when
        // a call is running or logged, or when an account can call.
        Item {
            id: callsItem
            objectName: "callsItem"
            visible: Calls.callsJson !== "[]" || Calls.logJson !== "[]" || Calls.noticesJson !== "[]" || root.canCall
            Layout.alignment: Qt.AlignHCenter
            implicitWidth: callsButton.implicitWidth
            implicitHeight: callsButton.implicitHeight
            IconButton {
                id: callsButton
                objectName: "callsButton"
                glyph: "phone"
                tip: Calls.missedUnseen > 0 ? App.trArgs("call-list-rail-missed", JSON.stringify({ n: Calls.missedUnseen }), App.revision) : App.tr("call-list-rail", App.revision)
                night: true
                iconColor: Calls.missedUnseen > 0 || Calls.ringing > 0 ? Theme.accent : Theme.sidebarText
                onClicked: root.callsRequested()
            }
            Rectangle {
                objectName: "callsBadge"
                visible: Calls.missedUnseen > 0
                x: parent.width - width
                y: 0
                height: Theme.px(16)
                width: Math.max(height, callsBadgeText.implicitWidth + Theme.s1)
                radius: height / 2
                color: Theme.danger
                Accessible.ignored: true
                Txt {
                    id: callsBadgeText
                    anchors.centerIn: parent
                    text: Calls.missedUnseen > 9 ? "9+" : String(Calls.missedUnseen)
                    color: Theme.dangerOn
                    font.bold: true
                    font.pixelSize: Theme.px(10)
                    wrapMode: Text.NoWrap
                }
            }
        }
        IconButton {
            glyph: "bookmark-simple"
            tip: App.tr("bookmarks-rail", App.revision)
            night: true
            Layout.alignment: Qt.AlignHCenter
            onClicked: root.bookmarksRequested()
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
                ? App.trArgs("notify-paused-until", JSON.stringify({ time: Util.clockTime(Notifications.pausedUntilMs) }), App.revision)
                : App.tr("notify-pause", App.revision)
            night: true
            iconColor: Notifications.pausedUntilMs > 0 ? Theme.accent : Theme.sidebarText
            Layout.alignment: Qt.AlignHCenter
            onClicked: pauseMenu.popup()
        }
        IconButton {
            objectName: "helpButton"
            glyph: "question"
            tip: App.tr("help-open", App.revision)
            night: true
            Layout.alignment: Qt.AlignHCenter
            onClicked: root.helpRequested()
        }
        IconButton {
            glyph: "gear"
            tip: App.tr("settings-open", App.revision)
            night: true
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: Theme.s2
            onClicked: root.settingsRequested()
        }
    }
    PauseMenu {
        id: pauseMenu
    }

    readonly property alias areaContextMenu: areaMenu
    AppMenu {
        id: areaMenu
        objectName: "areaMenu"
        property string areaId
        property string areaName
        background: Rectangle {
            implicitWidth: Theme.px(240)
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
        }
        MenuItem {
            objectName: "areaMarkAllReadItem"
            text: App.tr("area-mark-all-read", App.revision)
            onTriggered: root.markAllReadRequested("", areaMenu.areaId, "", areaMenu.areaName)
        }
        // "All" is no area of its own: it cannot be renamed or deleted.
        MenuItem {
            visible: areaMenu.areaId !== ""
            height: visible ? implicitHeight : 0
            text: App.tr("area-rename", App.revision)
            onTriggered: dialogs.rename(areaMenu.areaId, areaMenu.areaName)
        }
        MenuItem {
            visible: areaMenu.areaId !== ""
            height: visible ? implicitHeight : 0
            text: App.tr("area-delete", App.revision)
            onTriggered: dialogs.remove(areaMenu.areaId, areaMenu.areaName)
        }
    }
    AreaDialogs {
        id: dialogs
    }
}
