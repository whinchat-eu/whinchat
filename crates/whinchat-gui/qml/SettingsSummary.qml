import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Summary (EXPERIMENTAL): the switch (off until the person turns it on) and the model server the
// text is sent to for a summary: an address on this computer, or, after the person confirmed it,
// on their own network. The token is kept in the system keyring, never shown again.
Item {
    id: root
    objectName: "summaryPage"
    readonly property var view: Util.parseObject(Ai.stateJson) || ({})
    readonly property var sum: view.summary || ({})
    readonly property bool allowed: Ai.allowed
    readonly property bool on: sum.enabled === true
    readonly property bool plainLan: sum.allowLan === true && (sum.url || "").indexOf("http://") === 0

    function closePopups() {
        lan.close()
    }
    function apply() {
        Ai.setSummaryServer(url.text.trim(), sum.allowLan === true, model.text.trim())
    }

    ConfirmDialog {
        id: lan
        objectName: "lanDialog"
        title: App.tr("ai-summary-lan-title", App.revision)
        message: App.tr("ai-summary-lan-text", App.revision)
        confirmText: App.tr("ai-summary-lan-confirm", App.revision)
        onConfirmed: Ai.setSummaryServer(url.text.trim(), true, model.text.trim())
    }

    SettingsPage {
        anchors.fill: parent
        title: App.tr("settings-page-summary", App.revision)

        Txt {
            text: App.tr("ai-experimental", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
        }
        Txt {
            text: App.tr("ai-summary-intro", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Txt {
            visible: !root.allowed
            text: App.tr("ai-forbidden", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        SwitchRow {
            objectName: "summarySwitch"
            enabled: root.allowed
            label: App.tr("ai-summary-switch", App.revision)
            hint: App.tr("ai-summary-switch-hint", App.revision)
            value: root.on
            Layout.fillWidth: true
            onToggledTo: on => Ai.setSummaryEnabled(on)
        }
        ColumnLayout {
            visible: root.on
            spacing: Theme.s2
            Layout.fillWidth: true
            Txt {
                text: App.tr("ai-summary-url", App.revision)
                font.bold: true
                Layout.fillWidth: true
            }
            InputField {
                id: url
                objectName: "summaryUrl"
                text: root.sum.url || ""
                placeholderText: App.tr("ai-summary-url-example", App.revision)
                invalid: (root.sum.endpointError || "") !== ""
                Accessible.name: App.tr("ai-summary-url", App.revision)
                Layout.fillWidth: true
                onEditingFinished: root.apply()
            }
            Txt {
                objectName: "endpointError"
                visible: (root.sum.endpointError || "") !== ""
                text: App.tr("ai-summary-endpoint-" + (root.sum.endpointError || "syntax"), App.revision)
                color: Theme.warn
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
                Accessible.role: Accessible.AlertMessage
            }
            Txt {
                text: App.tr("ai-summary-url-hint", App.revision)
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
            }
            SwitchRow {
                objectName: "lanSwitch"
                label: App.tr("ai-summary-lan", App.revision)
                hint: App.tr("ai-summary-lan-hint", App.revision)
                value: root.sum.allowLan === true
                Layout.fillWidth: true
                onToggledTo: on => {
                    if (on)
                        lan.open()
                    else
                        Ai.setSummaryServer(url.text.trim(), false, model.text.trim())
                }
            }
            Txt {
                objectName: "plainLanWarning"
                visible: root.plainLan
                text: App.tr("ai-summary-lan-plain", App.revision)
                color: Theme.warn
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
                Accessible.role: Accessible.AlertMessage
            }
            Txt {
                text: App.tr("ai-summary-model", App.revision)
                font.bold: true
                Layout.fillWidth: true
            }
            InputField {
                id: model
                objectName: "summaryModel"
                text: root.sum.model || ""
                Accessible.name: App.tr("ai-summary-model", App.revision)
                Layout.fillWidth: true
                onEditingFinished: root.apply()
            }
            Txt {
                text: App.tr("ai-summary-token", App.revision)
                font.bold: true
                Layout.fillWidth: true
            }
            Txt {
                visible: root.sum.tokenSet === true
                text: App.tr("ai-summary-token-set", App.revision)
                color: Theme.muted
                Layout.fillWidth: true
            }
            InputField {
                id: token
                objectName: "summaryToken"
                echoMode: TextInput.Password
                placeholderText: App.tr("ai-summary-token-placeholder", App.revision)
                Accessible.name: App.tr("ai-summary-token", App.revision)
                Layout.fillWidth: true
            }
            RowLayout {
                spacing: Theme.s2
                AppButton {
                    objectName: "tokenSave"
                    text: App.tr("ai-summary-token-save", App.revision)
                    enabled: token.text.trim() !== ""
                    onClicked: {
                        Ai.setSummaryToken(token.text)
                        token.clear()
                    }
                }
                AppButton {
                    visible: root.sum.tokenSet === true
                    text: App.tr("ai-summary-token-clear", App.revision)
                    onClicked: Ai.clearSummaryToken()
                }
            }
            Txt {
                text: App.trArgs("ai-summary-limits", JSON.stringify({ messages: root.sum.maxMessages || 0, chars: root.sum.maxChars || 0 }), App.revision)
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
            }
        }
    }
}
