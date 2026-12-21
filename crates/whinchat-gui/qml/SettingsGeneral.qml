import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// General: the language and the version of this program.
SettingsPage {
    id: page
    title: App.tr("settings-page-general", App.revision)

    ChoiceRow {
        Layout.fillWidth: true
        title: App.tr("settings-language", App.revision)
        current: App.language
        choices: [
            { value: "en", label: App.tr("language-name-en", App.revision) },
            { value: "de", label: App.tr("language-name-de", App.revision) },
            { value: "fr", label: App.tr("language-name-fr", App.revision) }
        ]
        onPicked: value => App.setLanguage(value)
    }
    Txt {
        text: App.tr("settings-version", App.revision) + " " + App.versionText()
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        Accessible.role: Accessible.StaticText
    }
}
