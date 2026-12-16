import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Night-blue column: brand, settings, own presence, search, conversations, account.
Rectangle {
    id: root
    signal chosen(string id)
    signal settingsRequested
    signal addAccountRequested

    function focusSearch() {
        search.forceActiveFocus()
        search.selectAll()
    }

    function openAccounts() {
        accountPopup.open()
    }
    function openPresence() {
        presenceMenu.openMenu()
    }
    function closePopups() {
        accountPopup.close()
        presenceMenu.closeMenu()
    }

    color: Theme.sidebar

    readonly property var accounts: Util.parse(App.accountsJson)
    readonly property var active: accounts.find(a => a.active) || accounts[0] || null

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Theme.s3
        spacing: Theme.s2

        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.s2
            Brand {
                size: 36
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
            IconButton {
                glyph: "gear"
                tip: App.tr("settings-open", App.revision)
                night: true
                onClicked: root.settingsRequested()
            }
        }
        PresenceMenu {
            id: presenceMenu
            night: true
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
            Keys.onDownPressed: list.focusList()
        }
        ConversationList {
            id: list
            filter: search.text
            Layout.fillWidth: true
            Layout.fillHeight: true
            onChosen: id => root.chosen(id)
        }
        Rectangle {
            color: Theme.sidebarLine
            Layout.fillWidth: true
            Layout.preferredHeight: 1
        }
        Button {
            id: accountButton
            visible: root.active !== null
            hoverEnabled: true
            focusPolicy: Qt.StrongFocus
            Layout.fillWidth: true
            implicitHeight: 56
            Accessible.name: App.tr("accounts-title", App.revision) + ": " + (root.active ? root.active.name : "")
            onClicked: accountPopup.open()
            background: Rectangle {
                radius: Theme.radiusM
                color: accountButton.hovered ? Theme.sidebarHover : "transparent"
                border.width: accountButton.visualFocus ? 2 : 0
                border.color: Theme.sidebarFocus
            }
            contentItem: RowLayout {
                spacing: Theme.s3
                Avatar {
                    name: root.active ? root.active.name : ""
                    size: 36
                    ringColor: Theme.sidebar
                    presence: App.presence
                    night: true
                }
                Txt {
                    text: root.active ? root.active.name : ""
                    color: Theme.sidebarText
                    font.bold: true
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                Icon {
                    name: "caret-down"
                    size: 14
                    color: Theme.sidebarMuted
                    rotation: 180
                }
            }
        }
    }

    Popup {
        id: accountPopup
        modal: false
        padding: Theme.s4
        width: Math.min(root.width - 2 * Theme.s3, 340)
        x: Theme.s3
        y: root.height - height - 64
        background: Rectangle {
            radius: Theme.radiusL
            color: Theme.card
            border.color: Theme.line
        }
        contentItem: AccountList {
            onAddRequested: {
                accountPopup.close()
                root.addAccountRequested()
            }
        }
    }
}
