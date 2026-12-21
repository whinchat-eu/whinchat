import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The settings: general, accounts, areas, security, privacy, backup and the connection log.
// A list of pages on the left (a row of buttons above on narrow windows).
Popup {
    id: root
    readonly property var pages: ["general", "accounts", "areas", "notifications", "focus", "alarm", "rules", "security", "privacy", "cache", "pgp", "plugins", "network", "policy", "support", "snippets", "crash", "translation", "summary", "backup", "connections"]
    property string page: "general"
    readonly property bool compact: width < 640
    signal addAccountRequested
    signal contactsRequested
    signal scheduledRequested

    // Opens the settings on `name`; `accountId` selects an account (accounts) or its data sheet (privacy).
    function openPage(name, accountId) {
        page = pages.indexOf(name) >= 0 ? name : "general"
        if (page === "accounts")
            accountsPage.show(accountId || "")
        if (page === "privacy")
            privacyPage.showSheet(accountId || "")
        open()
    }
    function closePopups() {
        accountsPage.closePopups()
        areasPage.closePopups()
        securityPage.closePopups()
        privacyPage.closePopups()
        cachePage.closePopups()
        pgpPage.closePopups()
        pluginsPage.closePopups()
        snippetsPage.closePopups()
        crashPage.closePopups()
        rulesPage.closePopups()
        translationPage.closePopups()
        summaryPage.closePopups()
        close()
    }

    modal: true
    focus: true
    anchors.centerIn: Overlay.overlay
    width: Math.min(Theme.settingsWidth, (Overlay.overlay ? Overlay.overlay.width : 800) - 2 * Theme.s4)
    height: compact ? (Overlay.overlay ? Overlay.overlay.height : 600) - 2 * Theme.s4
        : Math.min(640, (Overlay.overlay ? Overlay.overlay.height : 600) - 2 * Theme.s4)
    padding: Theme.s5
    closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutside

    // Wiping everything signs every account out: leave the settings with it.
    Connections {
        target: App
        function onSignedInChanged() {
            if (!App.signedIn)
                root.close()
        }
    }

    Overlay.modal: Rectangle { color: Theme.scrim }
    background: Rectangle {
        radius: Theme.radiusL
        color: Theme.panel
        border.color: Theme.line
    }
    contentItem: ColumnLayout {
        spacing: Theme.s3
        RowLayout {
            Layout.fillWidth: true
            Txt {
                text: App.tr("settings-title", App.revision)
                font.bold: true
                font.pixelSize: Theme.fontTitle
                Layout.fillWidth: true
                Accessible.role: Accessible.Heading
            }
            IconButton {
                glyph: "x"
                tip: App.tr("settings-close", App.revision)
                onClicked: root.close()
            }
        }
        GridLayout {
            columns: root.compact ? 1 : 2
            columnSpacing: Theme.s5
            rowSpacing: Theme.s3
            Layout.fillWidth: true
            Layout.fillHeight: true

            ListView {
                id: nav
                orientation: root.compact ? ListView.Horizontal : ListView.Vertical
                model: root.pages
                spacing: Theme.s1
                clip: true
                boundsBehavior: Flickable.StopAtBounds
                Layout.fillWidth: root.compact
                Layout.fillHeight: !root.compact
                Layout.preferredWidth: root.compact ? -1 : 190
                Layout.preferredHeight: root.compact ? Theme.control : -1
                Accessible.role: Accessible.PageTabList
                Accessible.name: App.tr("settings-title", App.revision)
                delegate: ChoiceButton {
                    required property string modelData
                    height: Theme.control
                    width: root.compact ? implicitWidth : ListView.view.width
                    label: App.tr("settings-page-" + modelData, App.revision)
                    on: root.page === modelData
                    Accessible.role: Accessible.PageTab
                    onClicked: root.page = modelData
                }
            }
            StackLayout {
                currentIndex: Math.max(0, root.pages.indexOf(root.page))
                Layout.fillWidth: true
                Layout.fillHeight: true
                SettingsGeneral {}
                SettingsAccounts {
                    id: accountsPage
                    onAddRequested: root.addAccountRequested()
                    onDataSheetRequested: id => root.openPage("privacy", id)
                }
                SettingsAreas {
                    id: areasPage
                }
                SettingsNotifications {}
                SettingsFocus {}
                SettingsAlarm {
                    onContactsRequested: root.contactsRequested()
                }
                SettingsRules {
                    id: rulesPage
                    onScheduledRequested: root.scheduledRequested()
                }
                SettingsSecurity {
                    id: securityPage
                }
                SettingsPrivacy {
                    id: privacyPage
                }
                SettingsCache {
                    id: cachePage
                }
                SettingsPgp {
                    id: pgpPage
                }
                SettingsPlugins {
                    id: pluginsPage
                }
                SettingsNetwork {}
                SettingsPolicy {}
                SettingsSupport {}
                SnippetsSettings {
                    id: snippetsPage
                }
                SettingsCrashReports {
                    id: crashPage
                }
                SettingsTranslation {
                    id: translationPage
                }
                SettingsSummary {
                    id: summaryPage
                }
                SettingsBackup {}
                TrafficLog {}
            }
        }
    }
}
