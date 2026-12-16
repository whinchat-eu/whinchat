import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

ApplicationWindow {
    id: win

    // Narrow windows show either the list or the history, with a back button.
    readonly property bool narrow: width < Theme.narrowBelow
    property bool chatOpen: false
    property bool addingAccount: false
    readonly property string signInState: App.signInState
    readonly property bool showSignIn: !App.signedIn || addingAccount
        || signInState === "waiting" || signInState === "browser" || signInState === "failed"

    visible: true
    width: 1040
    height: 680
    minimumWidth: 360
    minimumHeight: 480
    title: App.tr("app-name", App.revision)
    color: Theme.canvas
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontBody
    Component.onCompleted: App.init()

    // Basic-style controls take their colours from the palette.
    palette {
        window: Theme.canvas
        windowText: Theme.text
        base: Theme.card
        text: Theme.text
        button: Theme.card
        buttonText: Theme.text
        highlight: Theme.accent
        highlightedText: Theme.accentText
        dark: Theme.muted
        mid: Theme.line
        light: Theme.card
        toolTipBase: Theme.sidebar
        toolTipText: Theme.sidebarText
    }

    Binding { target: Theme; property: "mode"; value: App.theme }
    Binding { target: Theme; property: "accentChoice"; value: App.accent }
    Binding { target: Theme; property: "themeText"; value: App.themeJson(Theme.themeId) }
    Binding { target: Util; property: "language"; value: App.language || "en" }

    // Opens the settings on a page ("general", "accounts", "areas", "security", "privacy",
    // "connections"); `accountId` selects an account page or, for privacy, its data sheet.
    function openSettings(page, accountId) {
        settings.openPage(page || "general", accountId || "")
    }
    function openSecurity(accountId, convId, subject) {
        security.show(accountId, convId, subject)
    }
    function openAddAccount() {
        settings.close()
        addingAccount = true
    }
    function openPresence() {
        sidebar.openPresence()
    }
    function closePopups() {
        settings.closePopups()
        security.close()
        sidebar.closePopups()
        rail.closePopups()
    }

    onSignInStateChanged: if (signInState === "done") {
        addingAccount = false
        // The core suggested label, colour, abbreviation and area: show them for adjusting.
        if (App.lastAddedAccount !== "")
            Qt.callLater(() => win.openSettings("accounts", App.lastAddedAccount))
    }

    Shortcut {
        sequence: "Escape"
        enabled: win.narrow && win.chatOpen && !win.showSignIn
        onActivated: win.chatOpen = false
    }
    Shortcut {
        sequence: "Ctrl+,"
        onActivated: win.openSettings("general")
    }
    Shortcut {
        sequence: "Ctrl+K"
        enabled: !win.showSignIn
        onActivated: {
            win.chatOpen = false
            sidebar.focusSearch()
        }
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        ErrorBar {
            Layout.fillWidth: true
        }
        UpdateNotice {
            Layout.fillWidth: true
        }
        Item {
            Layout.fillWidth: true
            Layout.fillHeight: true

            SignInView {
                anchors.fill: parent
                visible: win.showSignIn
                canGoBack: win.addingAccount
                onClosed: win.addingAccount = false
            }

            RowLayout {
                anchors.fill: parent
                visible: !win.showSignIn
                spacing: 0

                Rail {
                    id: rail
                    visible: !win.narrow || !win.chatOpen
                    compact: win.narrow
                    Layout.fillHeight: true
                    Layout.preferredWidth: win.narrow ? Theme.railCompactWidth : Theme.railWidth
                }
                Sidebar {
                    id: sidebar
                    visible: !win.narrow || !win.chatOpen
                    Layout.fillHeight: true
                    Layout.fillWidth: win.narrow
                    Layout.preferredWidth: Theme.sidebarWidth
                    onChosen: (accountId, convId) => {
                        App.selectConversation(accountId, convId)
                        win.chatOpen = true
                    }
                    onSettingsRequested: win.openSettings("general")
                    onAccountsRequested: id => win.openSettings("accounts", id)
                }
                MessageView {
                    visible: !win.narrow || win.chatOpen
                    narrow: win.narrow
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    onBackRequested: win.chatOpen = false
                    onSecurityRequested: (accountId, convId, subject) => win.openSecurity(accountId, convId, subject)
                }
            }
        }
    }
    SettingsDialog {
        id: settings
        onAddAccountRequested: win.openAddAccount()
    }
    SecurityDialog {
        id: security
    }
    ScreenshotHook {
        window: win
    }
}
