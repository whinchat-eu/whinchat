import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Language and theme; changes apply at once through the App invokables.
Popup {
    id: root
    modal: true
    focus: true
    anchors.centerIn: Overlay.overlay
    width: Math.min(Theme.dialogWidth, Overlay.overlay.width - 2 * Theme.s4)
    padding: Theme.s5
    closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutside

    Overlay.modal: Rectangle { color: Theme.scrim }
    background: Rectangle {
        radius: Theme.radiusL
        color: Theme.panel
        border.color: Theme.line
    }
    contentItem: ColumnLayout {
        spacing: Theme.s5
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
}
