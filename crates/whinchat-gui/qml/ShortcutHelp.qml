import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Ctrl+/ or ?: every keyboard shortcut of the app. The list is fixed; docs/shortcuts.md has it too.
AppDialog {
    id: root
    title: App.tr("shortcut-help-title", App.revision)
    preferredWidth: Theme.px(620)

    // `keys` is what the person presses; the text says what it does.
    readonly property var groups: [
        { head: App.tr("shortcut-group-general", App.revision), items: [
            { keys: "Ctrl+K", text: App.tr("shortcut-switcher", App.revision) },
            { keys: "Ctrl+F", text: App.tr("shortcut-search", App.revision) },
            { keys: "Ctrl+Shift+C", text: App.tr("shortcut-contacts", App.revision) },
            { keys: "Ctrl+Shift+F", text: App.tr("shortcut-focus", App.revision) },
            { keys: "Ctrl+,", text: App.tr("shortcut-settings", App.revision) },
            { keys: "Ctrl+Shift+L", text: App.tr("shortcut-later", App.revision) },
            { keys: "Ctrl+Shift+B", text: App.tr("shortcut-bookmarks", App.revision) },
            { keys: "Ctrl+Shift+M", text: App.tr("shortcut-mentions", App.revision) },
            { keys: "Ctrl+/  ?", text: App.tr("shortcut-help", App.revision) },
            { keys: "F1", text: App.tr("shortcut-help-f1", App.revision) },
            { keys: "Esc", text: App.tr("shortcut-escape", App.revision) },
            { keys: Privacy.panicShortcut !== "" ? Privacy.panicShortcut : "-", text: App.tr("shortcut-panic", App.revision) } ] },
        { head: App.tr("shortcut-group-navigate", App.revision), items: [
            { keys: "Alt+Up / Alt+Down", text: App.tr("shortcut-prev-next", App.revision) },
            { keys: "Ctrl+Shift+U", text: App.tr("shortcut-next-unread", App.revision) },
            { keys: "Shift+Page Up", text: App.tr("shortcut-jump-new", App.revision) },
            { keys: "Shift+F10 / Menu", text: App.tr("shortcut-area-menu", App.revision) },
            { keys: "Ctrl+1 … Ctrl+9", text: App.tr("shortcut-area", App.revision) },
            { keys: "F6 / Shift+F6", text: App.tr("shortcut-focus-zone", App.revision) } ] },
        { head: App.tr("shortcut-group-write", App.revision), items: [
            { keys: "/", text: App.tr("shortcut-snippet", App.revision) },
            { keys: "Enter", text: App.tr("shortcut-send", App.revision) },
            { keys: "Shift+Enter", text: App.tr("shortcut-newline", App.revision) },
            { keys: "Ctrl+Enter", text: App.tr("shortcut-send-ctrl", App.revision) },
            { keys: "Ctrl+B / I / U / E", text: App.tr("shortcut-format", App.revision) },
            { keys: "Ctrl+Shift+X / C", text: App.tr("shortcut-format-more", App.revision) },
            { keys: "Up", text: App.tr("shortcut-edit-last", App.revision) },
            { keys: "Q", text: App.tr("shortcut-quote", App.revision) } ] },
        { head: App.tr("shortcut-group-messages", App.revision), items: [
            { keys: "Ctrl+Up / Ctrl+Down", text: App.tr("shortcut-message-cursor", App.revision) },
            { keys: "Enter / Menu", text: App.tr("shortcut-message-menu", App.revision) },
            { keys: "R / E", text: App.tr("shortcut-message-reply", App.revision) },
            { keys: "L / B", text: App.tr("shortcut-message-later", App.revision) } ] },
        { head: App.tr("shortcut-group-media", App.revision), items: [
            { keys: "+ / -", text: App.tr("shortcut-viewer-zoom", App.revision) },
            { keys: "0 / 1", text: App.tr("shortcut-viewer-fit", App.revision) },
            { keys: "Page Up / Page Down", text: App.tr("shortcut-viewer-step", App.revision) },
            { keys: "Home / End", text: App.tr("shortcut-viewer-ends", App.revision) },
            { keys: "Esc", text: App.tr("shortcut-viewer-close", App.revision) },
            { keys: "Left / Right", text: App.tr("shortcut-voice-seek", App.revision) } ] },
        { head: App.tr("shortcut-group-calendar", App.revision), items: [
            { keys: "Ctrl+Shift+K", text: App.tr("shortcut-calendar", App.revision) },
            { keys: "Left / Right", text: App.tr("shortcut-calendar-period", App.revision) },
            { keys: "T", text: App.tr("shortcut-calendar-today", App.revision) },
            { keys: "W / A", text: App.tr("shortcut-calendar-view", App.revision) },
            { keys: "F5", text: App.tr("shortcut-calendar-refresh", App.revision) } ] },
        { head: App.tr("shortcut-group-split", App.revision), items: [
            { keys: "Ctrl+Alt+Right", text: App.tr("shortcut-split-open", App.revision) },
            { keys: "Ctrl+Alt+Left", text: App.tr("shortcut-split-close", App.revision) },
            { keys: "Left / Right", text: App.tr("shortcut-split-resize", App.revision) } ] },
        { head: App.tr("shortcut-group-calls", App.revision), items: [
            { keys: "Ctrl+Alt+A", text: App.tr("shortcut-call-accept", App.revision) },
            { keys: "Ctrl+Alt+D", text: App.tr("shortcut-call-decline", App.revision) },
            { keys: "Ctrl+Alt+H", text: App.tr("shortcut-call-hangup", App.revision) },
            { keys: "Ctrl+Alt+M", text: App.tr("shortcut-call-mute", App.revision) },
            { keys: "Ctrl+Alt+V", text: App.tr("shortcut-call-camera", App.revision) },
            { keys: "Enter / Esc", text: App.tr("shortcut-call-ring", App.revision) },
            { keys: "Esc", text: App.tr("shortcut-call-mini", App.revision) } ] },
        { head: App.tr("shortcut-group-window", App.revision), items: [
            { keys: "Ctrl+Shift+N", text: App.tr("shortcut-window-open", App.revision) },
            { keys: "Ctrl+Shift+N", text: App.tr("shortcut-window-back", App.revision) },
            { keys: "Ctrl+W", text: App.tr("shortcut-window-close", App.revision) },
            { keys: "Ctrl+Tab / Ctrl+Shift+Tab", text: App.tr("shortcut-window-cycle", App.revision) },
            { keys: "F6 / Shift+F6", text: App.tr("shortcut-window-focus", App.revision) } ] }
    ]

    Repeater {
        model: root.groups
        delegate: ColumnLayout {
            required property var modelData
            Layout.fillWidth: true
            spacing: Theme.s1
            Txt {
                text: modelData.head
                font.bold: true
                Layout.fillWidth: true
                Layout.topMargin: Theme.s2
                Accessible.role: Accessible.Heading
            }
            Repeater {
                model: modelData.items
                delegate: RowLayout {
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: Theme.s3
                    Accessible.role: Accessible.StaticText
                    Accessible.name: modelData.keys + ": " + modelData.text
                    Rectangle {
                        Layout.preferredWidth: Theme.px(190)
                        Layout.preferredHeight: keyText.implicitHeight + Theme.s2
                        radius: Theme.radiusS
                        color: Theme.card
                        border.width: 1
                        border.color: Theme.outline
                        Txt {
                            id: keyText
                            anchors.centerIn: parent
                            text: modelData.keys
                            font.bold: true
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.NoWrap
                            Accessible.ignored: true
                        }
                    }
                    Txt {
                        text: modelData.text
                        Layout.fillWidth: true
                        Accessible.ignored: true
                    }
                }
            }
        }
    }
}
