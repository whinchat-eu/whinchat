import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// F1 and the "?" button of the rail: a short help that works offline. Where to start, what the
// padlocks of messages and calls mean (the same words as the padlocks themselves), what is new in
// this version, and the way to the shortcuts and to the setup assistant. All text is built in.
AppDialog {
    id: root
    objectName: "helpDialog"
    title: App.tr("help-title", App.revision)
    preferredWidth: Theme.px(640)

    signal shortcutsRequested
    signal manualRequested
    signal setupRequested

    // The built-in list of "What's new" (a JSON array of texts).
    // The list is in the language of the program (App.revision: it changes with it).
    readonly property var news: App.revision >= 0 ? Util.parse(App.whatsNew()) : []
    readonly property var messageLevels: ["unprotected", "encrypted", "e2e", "quantum"]
    readonly property var callLevels: ["none", "transport", "e2e"]

    Txt {
        text: App.tr("help-start-title", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("help-start-text", App.revision)
        Layout.fillWidth: true
    }
    Flow {
        Layout.fillWidth: true
        spacing: Theme.s2
        AppButton {
            objectName: "helpManual"
            text: App.tr("manual-open", App.revision)
            Accessible.description: App.tr("manual-open-hint", App.revision)
            onClicked: root.manualRequested()
        }
        AppButton {
            objectName: "helpShortcuts"
            text: App.tr("shortcut-help-button", App.revision)
            onClicked: root.shortcutsRequested()
        }
        AppButton {
            objectName: "helpSetup"
            text: App.tr("wizard-run-again", App.revision)
            onClicked: root.setupRequested()
        }
    }

    Txt {
        text: App.tr("help-locks-title", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("help-locks-intro", App.revision)
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("help-locks-messages", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Repeater {
        model: root.messageLevels
        delegate: ColumnLayout {
            required property string modelData
            objectName: "helpLevel-" + modelData
            Layout.fillWidth: true
            spacing: Theme.s1
            Accessible.role: Accessible.StaticText
            Accessible.name: App.tr("level-" + modelData, App.revision) + ". " + App.tr("level-" + modelData + "-hint", App.revision)
            SecurityIcon {
                level: modelData
                interactive: false
                showLabel: true
                Accessible.ignored: true
            }
            Txt {
                text: App.tr("level-" + modelData + "-hint", App.revision)
                color: Theme.muted
                Layout.fillWidth: true
                Layout.leftMargin: Theme.iconSize + Theme.s2
                Accessible.ignored: true
            }
        }
    }
    Txt {
        text: App.tr("help-locks-calls", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        Layout.topMargin: Theme.s1
    }
    Repeater {
        model: root.callLevels
        delegate: ColumnLayout {
            required property string modelData
            objectName: "helpCallLevel-" + modelData
            Layout.fillWidth: true
            spacing: Theme.s1
            Accessible.role: Accessible.StaticText
            Accessible.name: App.tr("call-security-" + modelData, App.revision) + ". " + App.tr("call-security-" + modelData + "-hint", App.revision)
            CallSecurityBadge {
                security: modelData
                wrap: true
                Layout.fillWidth: true
                Accessible.ignored: true
            }
            Txt {
                text: App.tr("call-security-" + modelData + "-hint", App.revision)
                color: Theme.muted
                Layout.fillWidth: true
                Layout.leftMargin: Theme.iconSize + Theme.s2
                Accessible.ignored: true
            }
        }
    }
    Txt {
        text: App.tr("help-locks-keys", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }

    Txt {
        text: App.tr("help-new-title", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("settings-version", App.revision) + " " + App.versionText()
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Repeater {
        model: root.news
        delegate: RowLayout {
            required property string modelData
            objectName: "helpNews"
            Layout.fillWidth: true
            spacing: Theme.s2
            Accessible.role: Accessible.StaticText
            Accessible.name: modelData
            Txt {
                text: "•"
                Layout.alignment: Qt.AlignTop
                Accessible.ignored: true
            }
            Txt {
                text: modelData
                Layout.fillWidth: true
                Accessible.ignored: true
            }
        }
    }

    Txt {
        text: App.tr("help-more-title", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("help-more-text", App.revision)
        Layout.fillWidth: true
    }
}
