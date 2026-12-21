import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The organisation's policy, read-only: which files are in force, what they fix and
// why (the file), what was ignored. `App.policyJson` is described in docs/gui-contract.md.
SettingsPage {
    id: root
    readonly property var view: Util.parseObject(App.policyJson) || ({})
    readonly property var files: view.files || []
    readonly property var warnings: view.warnings || []
    readonly property var locked: view.locked || ({})
    readonly property var rules: view.rules || []
    readonly property var lockedKeys: Object.keys(locked)

    title: App.tr("settings-page-policy", App.revision)

    Txt {
        objectName: "policyNone"
        visible: !root.view.present
        text: App.tr("policy-none", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        visible: root.view.present === true
        text: App.tr("policy-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        visible: root.view.present === true
        text: App.tr("policy-files", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    Repeater {
        model: root.files
        delegate: ColumnLayout {
            required property var modelData
            Layout.fillWidth: true
            spacing: 2
            Txt {
                objectName: "policyFile"
                text: modelData.name + (modelData.ignored !== "" ? " — " + App.tr("policy-file-ignored", App.revision) : "")
                color: modelData.ignored !== "" ? Theme.danger : Theme.text
                Layout.fillWidth: true
            }
            Txt {
                visible: modelData.ignored !== ""
                text: modelData.ignored
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
            }
            Txt {
                visible: modelData.description !== ""
                text: modelData.description
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
            }
        }
    }
    Txt {
        visible: root.lockedKeys.length > 0
        text: App.tr("policy-locked", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    Repeater {
        model: root.lockedKeys
        delegate: Txt {
            required property string modelData
            objectName: "policyLocked"
            text: App.tr("policy-setting-" + modelData.replace(/_/g, "-"), App.revision) + ": "
                + App.tr(root.locked[modelData].value ? "policy-value-on" : "policy-value-off", App.revision)
                + "  (" + root.locked[modelData].source + ")"
            Layout.fillWidth: true
        }
    }
    Txt {
        visible: root.rules.length > 0
        text: App.tr("policy-rules", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    Repeater {
        model: root.rules
        delegate: Txt {
            required property var modelData
            objectName: "policyRule"
            text: App.tr("policy-rule-" + modelData.id, App.revision)
                + (modelData.value === "forbidden" ? "" : ": " + modelData.value)
                + "  (" + modelData.source + ")"
            Layout.fillWidth: true
        }
    }
    Txt {
        visible: root.warnings.length > 0
        text: App.tr("policy-warnings", App.revision)
        font.bold: true
        color: Theme.danger
        Layout.fillWidth: true
    }
    Repeater {
        model: root.warnings
        delegate: Txt {
            required property string modelData
            objectName: "policyWarning"
            text: modelData
            color: Theme.muted
            Layout.fillWidth: true
        }
    }
}
