import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

SettingsPage {
    title: App.tr("settings-page-general", App.revision)

    ChoiceRow {
        Layout.fillWidth: true
        title: App.tr("settings-language", App.revision)
        current: App.language
        choices: [
            { value: "en", label: App.tr("language-name-en", App.revision) },
            { value: "de", label: App.tr("language-name-de", App.revision) }
        ]
        onPicked: value => App.setLanguage(value)
    }
    ChoiceRow {
        Layout.fillWidth: true
        title: App.tr("settings-theme", App.revision)
        current: App.theme
        choices: [
            { value: "system", label: App.tr("theme-system", App.revision) },
            { value: "light", label: App.tr("theme-light", App.revision) },
            { value: "dark", label: App.tr("theme-dark", App.revision) }
        ]
        onPicked: value => App.setTheme(value)
    }
}
