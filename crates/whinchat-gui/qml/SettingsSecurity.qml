import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Global security switch, the protection level of every account and what the symbols mean.
SettingsPage {
    id: root
    title: App.tr("settings-page-security", App.revision)

    function closePopups() {
        security.close()
        allow.close()
        panic.closePopups()
    }

    SecurityDialog {
        id: security
    }
    AllowUnprotectedDialog {
        id: allow
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("security-require-quantum", App.revision)
        hint: App.tr("security-require-quantum-hint", App.revision)
        value: App.requireQuantumSafe
        enabled: Util.policyLock(App.policyJson, "require_quantum_safe") === null
        onToggledTo: on => App.setRequireQuantumSafe(on)
    }
    PolicyNote { lockKey: "require_quantum_safe" }
    Txt {
        text: App.tr("security-accounts", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
    }
    Repeater {
        model: AccountsModel
        delegate: ColumnLayout {
            id: entry
            required property var model
            Layout.fillWidth: true
            spacing: Theme.s2
            AccountRow {
                model: entry.model
                Layout.fillWidth: true
                onActivated: security.show(entry.model.accountId, "", entry.model.label)
                onSecurityRequested: security.show(entry.model.accountId, "", entry.model.label)
            }
            RowLayout {
                visible: entry.model.state === "blocked"
                spacing: Theme.s3
                Layout.fillWidth: true
                Txt {
                    text: entry.model.errorText
                    color: Theme.danger
                    Layout.fillWidth: true
                }
                AppButton {
                    text: App.tr("unprotected-allow-anyway", App.revision)
                    onClicked: allow.ask(entry.model.accountId, entry.model.label)
                }
            }
        }
    }
    Txt {
        text: App.tr("security-legend", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
    }
    Repeater {
        model: ["unprotected", "encrypted", "e2e", "quantum"]
        delegate: RowLayout {
            id: legend
            required property string modelData
            Layout.fillWidth: true
            spacing: Theme.s3
            SecurityIcon {
                level: legend.modelData
                interactive: false
                size: Theme.px(24)
                Layout.alignment: Qt.AlignTop
            }
            ColumnLayout {
                spacing: 0
                Layout.fillWidth: true
                Txt {
                    text: App.tr("level-" + legend.modelData, App.revision)
                    font.bold: true
                    color: Theme.levelColor(legend.modelData, false)
                    Layout.fillWidth: true
                }
                Txt {
                    text: App.tr("level-" + legend.modelData + "-hint", App.revision)
                    color: Theme.muted
                    Layout.fillWidth: true
                }
            }
        }
    }
    PanicLockSettings {
        id: panic
        Layout.fillWidth: true
    }
}
