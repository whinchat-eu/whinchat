import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Night-blue column: brand, own presence, search, blocked accounts,
// the shared conversation list and the accounts button.
Rectangle {
    id: root
    signal chosen(string accountId, string convId)
    signal accountsRequested(string accountId)
    signal splitRequested(string accountId, string convId)
    signal windowRequested(string accountId, string convId)
    signal laterRequested(string accountId, string convId, string title)
    signal messageRequested(string accountId, string convId, string messageId)
    signal spaceRoomsRequested(string accountId, string spaceId, string name, bool invited)
    // "Mark all as read" of an account or a space; the window asks first.
    signal markAllReadRequested(string accountId, string areaId, string spaceId, string name)

    readonly property alias conversationList: list
    readonly property alias searchResults: results
    readonly property alias searchField: search
    // More than two characters in the field search the messages of all accounts; fewer filter the list.
    readonly property bool searching: search.text.trim().length > 2

    function focusSearch() {
        search.forceActiveFocus()
        search.selectAll()
    }
    function openPresence() {
        presenceMenu.openMenu()
    }
    function openFocus() {
        focusMenu.openMenu()
    }
    signal focusSettingsRequested
    signal sharedStatusRequested
    signal contactRequested(string accountId, string name)
    function closePopups() {
        presenceMenu.closeMenu()
        focusMenu.closeMenu()
    }

    color: Theme.sidebar

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.s3
        spacing: Theme.s2

        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.s2
            Brand {
                size: Theme.px(36)
                night: true
                small: true
            }
            Txt {
                text: App.tr("app-name", App.revision)
                color: Theme.sidebarText
                font.bold: true
                font.pixelSize: Theme.fontTitle
                Layout.fillWidth: true
            }
        }
        PresenceMenu {
            id: presenceMenu
            night: true
            visible: App.currentKey === "" || App.currentCapPresence
            onSharedRequested: root.sharedStatusRequested()
        }
        FocusMenu {
            id: focusMenu
            night: true
            Layout.fillWidth: true
            onEditRequested: root.focusSettingsRequested()
        }
        InputField {
            id: search
            glyph: "magnifying-glass"
            clearable: true
            night: true
            placeholderText: App.tr("conversations-search", App.revision)
            Accessible.name: App.tr("conversations-search", App.revision)
            Layout.fillWidth: true
            Layout.topMargin: Theme.s1
            Keys.onEscapePressed: clear()
            Keys.onDownPressed: root.searching ? results.focusList() : list.focusList()
        }
        BlockedBanner {
            Layout.fillWidth: true
            onDetailsRequested: id => root.accountsRequested(id)
        }
        SpaceBar {
            Layout.fillWidth: true
            onRoomsRequested: (accountId, spaceId, name, invited) => root.spaceRoomsRequested(accountId, spaceId, name, invited)
            onMarkAllReadRequested: (accountId, spaceId, name) => root.markAllReadRequested(accountId, "", spaceId, name)
        }
        SearchResults {
            id: results
            visible: root.searching
            query: search.text
            Layout.fillWidth: true
            Layout.fillHeight: true
            onOpened: (accountId, convId, messageId) => root.messageRequested(accountId, convId, messageId)
            onContactRequested: (accountId, name) => root.contactRequested(accountId, name)
            onConversationChosen: (accountId, convId) => root.chosen(accountId, convId)
        }
        ConversationList {
            id: list
            visible: !root.searching
            filter: search.text
            Layout.fillWidth: true
            Layout.fillHeight: true
            onChosen: (accountId, convId) => root.chosen(accountId, convId)
            onSplitRequested: (accountId, convId) => root.splitRequested(accountId, convId)
            onWindowRequested: (accountId, convId) => root.windowRequested(accountId, convId)
            onLaterRequested: (accountId, convId, title) => root.laterRequested(accountId, convId, title)
            onMarkAllReadRequested: (accountId, name) => root.markAllReadRequested(accountId, "", "", name)
        }
        Rectangle {
            color: Theme.sidebarLine
            Layout.fillWidth: true
            Layout.preferredHeight: 1
        }
        Button {
            id: accountsButton
            hoverEnabled: true
            focusPolicy: Qt.StrongFocus
            Layout.fillWidth: true
            implicitHeight: Theme.px(48)
            Accessible.name: App.tr("accounts-title", App.revision)
            onClicked: root.accountsRequested("")
            background: Rectangle {
                radius: Theme.radiusM
                color: accountsButton.hovered ? Theme.sidebarHover : "transparent"
                border.width: accountsButton.visualFocus ? 2 : 0
                border.color: Theme.sidebarFocus
            }
            contentItem: RowLayout {
                spacing: Theme.s3
                Row {
                    spacing: -Theme.s1
                    Repeater {
                        model: AccountsModel
                        delegate: AccountDot {
                            required property var model
                            accountColor: model.color
                            abbr: model.abbr
                            label: model.label
                            size: Theme.px(22)
                            showAbbr: true
                            night: true
                            tip: false
                        }
                    }
                }
                Txt {
                    text: App.tr("accounts-title", App.revision)
                    color: Theme.sidebarText
                    font.bold: true
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                Icon {
                    name: "caret-left"
                    rotation: 180
                    size: Theme.px(14)
                    color: Theme.sidebarMuted
                }
            }
        }
    }
}
