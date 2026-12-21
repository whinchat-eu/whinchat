import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Display, input and accessibility choices: text size, compact and split view, abbreviations
// of accounts, how Enter sends, reduced motion, and the list of keyboard shortcuts.
ColumnLayout {
    id: root
    spacing: Theme.s4

    // Text size: the presets and a free percentage between 80 and 200.
    readonly property var presets: [90, 100, 125, 150]
    readonly property var presetTexts: [App.tr("font-small", App.revision), App.tr("font-normal", App.revision),
        App.tr("font-large", App.revision), App.tr("font-xlarge", App.revision)]
    property int shownScale: App.fontScale

    function setScale(n) {
        App.setUi("fontScale", String(Math.round(n)))
    }

    Connections {
        target: App
        function onFontScaleChanged() { root.shownScale = App.fontScale }
    }

    ShortcutHelp {
        id: help
    }

    Txt {
        text: App.tr("view-title", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.fillWidth: true
        Layout.topMargin: Theme.s3
        Accessible.role: Accessible.Heading
    }
    ChoiceRow {
        Layout.fillWidth: true
        title: App.tr("font-size", App.revision)
        current: String(App.fontScale)
        choices: root.presets.map((p, i) => ({ value: String(p), label: root.presetTexts[i] }))
        onPicked: value => root.setScale(Number(value))
    }
    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.s3
        AppSlider {
            id: slider
            from: 80
            to: 200
            stepSize: 5
            value: root.shownScale
            Layout.fillWidth: true
            Accessible.name: App.tr("font-scale-slider", App.revision)
            Accessible.description: App.tr("font-scale-hint", App.revision)
            onMoved: root.shownScale = value
            onCommitted: v => root.setScale(v)
        }
        Txt {
            text: App.trArgs("font-scale", JSON.stringify({ n: root.shownScale }), App.revision)
            font.bold: true
            wrapMode: Text.NoWrap
            Layout.preferredWidth: Theme.px(72)
            horizontalAlignment: Text.AlignRight
        }
    }
    Txt {
        text: App.tr("font-scale-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("view-compact", App.revision)
        hint: App.tr("view-compact-hint", App.revision)
        value: App.compact
        onToggledTo: on => App.setUi("compact", String(on))
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("view-split", App.revision)
        hint: App.tr("view-split-hint", App.revision)
        value: App.split
        onToggledTo: on => {
            App.setUi("split", String(on))
            if (!on)
                App.selectSecond("", "")
        }
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("window-restore", App.revision)
        hint: App.tr("window-restore-hint", App.revision)
        value: (Util.parseObject(Windows.stateJson) || {}).restore !== false
        onToggledTo: on => App.setUi("restoreWindows", String(on))
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("view-show-abbr", App.revision)
        hint: App.tr("view-show-abbr-hint", App.revision)
        value: App.showAbbr
        onToggledTo: on => App.setUi("showAbbr", String(on))
    }
    ChoiceRow {
        Layout.fillWidth: true
        title: App.tr("shortcut-send-mode", App.revision)
        current: App.sendMode
        choices: [
            { value: "enter", label: App.tr("shortcut-send-mode-enter", App.revision) },
            {
                value: "ctrl-enter",
                label: App.tr("shortcut-send-mode-ctrl", App.revision)
            }
        ]
        onPicked: value => App.setUi("sendMode", value)
    }
    ChoiceRow {
        Layout.fillWidth: true
        title: App.tr("a11y-motion", App.revision)
        current: App.reducedMotion
        choices: [
            { value: "system", label: App.tr("a11y-motion-system", App.revision) },
            { value: "on", label: App.tr("a11y-motion-on", App.revision) },
            { value: "off", label: App.tr("a11y-motion-off", App.revision) }
        ]
        onPicked: value => App.setUi("reducedMotion", value)
    }
    Txt {
        text: App.tr("a11y-motion-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    AppButton {
        text: App.tr("shortcut-help-button", App.revision)
        onClicked: help.open()
    }
}
