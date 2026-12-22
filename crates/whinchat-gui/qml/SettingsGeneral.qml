import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// General: the language and the version of this program.
SettingsPage {
    id: page
    title: App.tr("settings-page-general", App.revision)
    signal setupRequested
    signal helpRequested
    signal manualRequested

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
    // Help (F1) and the setup assistant of the first start, which can be run again.
    Flow {
        Layout.fillWidth: true
        spacing: Theme.s2
        AppButton {
            objectName: "settingsHelp"
            text: App.tr("help-open", App.revision)
            onClicked: page.helpRequested()
        }
        AppButton {
            objectName: "settingsManual"
            text: App.tr("manual-open", App.revision)
            Accessible.description: App.tr("manual-open-hint", App.revision)
            onClicked: page.manualRequested()
        }
        AppButton {
            objectName: "settingsRunSetup"
            text: App.tr("wizard-run-again", App.revision)
            Accessible.description: App.tr("wizard-run-again-hint", App.revision)
            onClicked: page.setupRequested()
        }
    }
    Txt {
        text: App.tr("settings-version", App.revision) + " " + App.versionText()
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        Accessible.role: Accessible.StaticText
    }
}
