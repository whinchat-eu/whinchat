import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

SettingsPage {
    id: page
    title: App.tr("settings-page-general", App.revision)

    // The names of the choices; each has a `theme-<name>` text.
    readonly property var themeIds: ["system", "light", "dark", "high-contrast-light",
        "high-contrast-dark", "solarized-light", "solarized-dark"]

    // What the custom accent had to change, as the lines under the colour picker.
    readonly property var info: Theme.accentInfo
    readonly property string min: Theme.highContrast ? "7" : "4.5"
    function ratio(r) { return (Math.floor(r * 10) / 10).toFixed(1) }
    function args(o) { return JSON.stringify(o) }
    readonly property string accentMessage: {
        if (info === null)
            return ""
        let t = ""
        if (info.fillAdjusted)
            t += App.trArgs("accent-contrast-fill", args({ color: info.accent, ratio: ratio(info.fillRatio), min: min }), App.revision) + " "
        if (info.linkAdjusted)
            t += App.trArgs("accent-contrast-link", args({ color: info.link, ratio: ratio(info.linkRatio), min: min }), App.revision)
        return t !== "" ? t.trim()
            : App.trArgs("accent-contrast-ok", args({ fill: ratio(info.fillRatio), link: ratio(info.linkRatio) }), App.revision)
    }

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
    ChoiceRow {
        Layout.fillWidth: true
        title: App.tr("settings-theme", App.revision)
        current: App.theme
        choices: page.themeIds.map(id => ({ value: id, label: App.tr("theme-" + id, App.revision) }))
        onPicked: value => App.setTheme(value)
    }
    ColumnLayout {
        Layout.fillWidth: true
        spacing: Theme.s2
        Txt {
            text: App.tr("settings-accent", App.revision)
            font.bold: true
            Layout.fillWidth: true
        }
        Txt {
            text: App.tr("settings-accent-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        ColorPicker {
            Layout.fillWidth: true
            current: App.accent !== "" ? App.accent : Theme.baseAccent
            onPicked: color => App.setAccent(color)
        }
        Txt {
            visible: page.accentMessage !== ""
            text: page.accentMessage
            color: Theme.text
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
            Accessible.role: Accessible.StaticText
        }
        AppButton {
            visible: App.accent !== ""
            text: App.tr("accent-reset", App.revision)
            onClicked: App.setAccent("")
        }
    }
    SettingsDisplay {
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("settings-version", App.revision) + " " + App.versionText()
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        Accessible.role: Accessible.StaticText
    }
}
