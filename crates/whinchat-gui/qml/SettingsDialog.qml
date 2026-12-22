import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The settings, in categories (a list on the left, a row of buttons above on narrow
// windows); a category with more than one page shows them as tabs above the page.
Popup {
    id: root
    // The order of the pages is the order of the StackLayout below.
    readonly property var pages: ["general", "accounts", "areas", "notifications", "focus", "alarm", "rules", "security", "privacy", "cache", "pgp", "plugins", "network", "policy", "support", "snippets", "crash", "translation", "summary", "backup", "connections", "appearance", "calls"]
    // Each page is in exactly one category; the first page opens with its category.
    readonly property var categories: [
        { id: "general", pages: ["general", "snippets", "backup"] },
        { id: "accounts", pages: ["accounts", "areas"] },
        { id: "notifications", pages: ["notifications", "focus", "alarm", "rules"] },
        { id: "calls", pages: ["calls"] },
        { id: "privacy", pages: ["security", "privacy", "cache", "pgp", "crash"] },
        { id: "appearance", pages: ["appearance"] },
        { id: "ai", pages: ["translation", "summary"] },
        { id: "plugins", pages: ["plugins"] },
        { id: "advanced", pages: ["network", "policy", "connections", "support"] }
    ]
    property string page: "general"
    readonly property var category: categories.find(c => c.pages.indexOf(page) >= 0) || categories[0]
    readonly property bool compact: width < 640
    signal addAccountRequested
    signal contactsRequested
    signal keysRequested
    signal scheduledRequested
    signal setupRequested
    signal helpRequested
    signal manualRequested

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
        callsPage.closePopups()
        crashPage.closePopups()
        rulesPage.closePopups()
        translationPage.closePopups()
        summaryPage.closePopups()
        close()
    }

    onOpened: nav.positionViewAtIndex(nav.currentIndex, ListView.Contain)
    modal: true
    focus: true
    anchors.centerIn: Overlay.overlay
    width: Math.min(Theme.settingsWidth, (Overlay.overlay ? Overlay.overlay.width : 800) - 2 * Theme.s4)
    height: compact ? (Overlay.overlay ? Overlay.overlay.height : 600) - 2 * Theme.s4
        : Math.min(Theme.px(760), (Overlay.overlay ? Overlay.overlay.height : 600) - 2 * Theme.s4)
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
                model: root.categories
                currentIndex: root.categories.indexOf(root.category)
                // Keep the chosen category in view (the row scrolls on narrow windows).
                onCurrentIndexChanged: positionViewAtIndex(currentIndex, ListView.Contain)
                spacing: Theme.s1
                clip: true
                boundsBehavior: Flickable.StopAtBounds
                Layout.fillWidth: root.compact
                Layout.fillHeight: !root.compact
                Layout.row: 0
                Layout.column: 0
                Layout.rowSpan: root.compact ? 1 : 2
                Layout.preferredWidth: root.compact ? -1 : 210
                Layout.preferredHeight: root.compact ? Theme.control : -1
                Accessible.role: Accessible.PageTabList
                Accessible.name: App.tr("settings-title", App.revision)
                delegate: ChoiceButton {
                    required property var modelData
                    height: Theme.control
                    width: root.compact ? implicitWidth : ListView.view.width
                    label: App.tr("settings-cat-" + modelData.id, App.revision)
                    on: root.category.id === modelData.id
                    Accessible.role: Accessible.PageTab
                    onClicked: root.page = modelData.pages[0]
                }
            }
            // The pages of the category; hidden when it has only one.
            Flow {
                objectName: "settingsTabs"
                visible: root.category.pages.length > 1
                spacing: Theme.s1
                Layout.row: root.compact ? 1 : 0
                Layout.column: root.compact ? 0 : 1
                Layout.fillWidth: true
                Accessible.role: Accessible.PageTabList
                Accessible.name: App.tr("settings-cat-" + root.category.id, App.revision)
                Repeater {
                    model: root.category.pages
                    delegate: ChoiceButton {
                        required property string modelData
                        label: App.tr("settings-page-" + modelData, App.revision)
                        on: root.page === modelData
                        Accessible.role: Accessible.PageTab
                        onClicked: root.page = modelData
                    }
                }
            }
            StackLayout {
                currentIndex: Math.max(0, root.pages.indexOf(root.page))
                Layout.row: root.compact ? 2 : 1
                Layout.column: root.compact ? 0 : 1
                Layout.fillWidth: true
                Layout.fillHeight: true
                SettingsGeneral {
                    onSetupRequested: root.setupRequested()
                    onHelpRequested: root.helpRequested()
                    onManualRequested: root.manualRequested()
                }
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
                    onKeysRequested: root.keysRequested()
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
                SettingsAppearance {}
                SettingsCalls {
                    id: callsPage
                }
            }
        }
    }
}
