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
    Binding { target: Util; property: "language"; value: App.language || "en" }

    function openSettings() {
        settings.open()
    }
    function openAccounts() {
        sidebar.openAccounts()
    }
    function openPresence() {
        sidebar.openPresence()
    }
    function closePopups() {
        settings.close()
        sidebar.closePopups()
    }

    onSignInStateChanged: if (signInState === "done") addingAccount = false

    Shortcut {
        sequence: "Escape"
        enabled: win.narrow && win.chatOpen && !win.showSignIn
        onActivated: win.chatOpen = false
    }
    Shortcut {
        sequence: "Ctrl+,"
        onActivated: win.openSettings()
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

                Sidebar {
                    id: sidebar
                    visible: !win.narrow || !win.chatOpen
                    Layout.fillHeight: true
                    Layout.fillWidth: win.narrow
                    Layout.preferredWidth: Theme.sidebarWidth
                    onChosen: id => {
                        App.selectConversation(id)
                        win.chatOpen = true
                    }
                    onSettingsRequested: win.openSettings()
                    onAddAccountRequested: win.addingAccount = true
                }
                MessageView {
                    visible: !win.narrow || win.chatOpen
                    narrow: win.narrow
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    onBackRequested: win.chatOpen = false
                }
            }
        }
    }
    SettingsDialog {
        id: settings
    }
    ScreenshotHook {
        window: win
    }
}
