import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Plugins (EXPERIMENTAL): the master switch (off until the person turns it on), the plugins of
// the plugin folder with their state (off, started on first use, running, failed), the
// permissions each one asks for (granted one by one, in a dialog that lists exactly the servers
// it may contact), and a test with a built-in mock provider. `App.pluginsJson` is described in
// docs/gui-contract.md.
Item {
    id: root
    readonly property var view: Util.parseObject(App.pluginsJson) || ({})
    readonly property var plugins: view.plugins || []
    readonly property var problems: view.problems || []
    readonly property bool available: view.available === true
    readonly property alias grantDialog: grant

    function closePopups() {
        grant.close()
    }
    function permKey(id) {
        return id === "log" ? "plugin-perm-log" : "plugin-perm-http-get"
    }
    function grantKey(id) {
        return id === "log" ? "plugin-grant-log" : "plugin-grant-http"
    }

    // The dialog names exactly the servers the manifest lists; what it shows is what is granted
    // (the core refuses a grant whose hosts changed meanwhile).
    AppDialog {
        id: grant
        objectName: "grantDialog"
        property string pluginName
        property string permission
        property var hosts: []
        title: App.tr("plugin-grant-title", App.revision)
        Txt {
            objectName: "grantText"
            text: App.trArgs(root.grantKey(grant.permission), JSON.stringify({ name: grant.pluginName }), App.revision)
            Layout.fillWidth: true
        }
        Repeater {
            model: grant.permission === "net.http_get" ? grant.hosts : []
            delegate: Txt {
                required property string modelData
                objectName: "grantHost"
                text: modelData
                font.bold: true
                Layout.fillWidth: true
            }
        }
        Txt {
            visible: grant.permission === "net.http_get"
            text: App.tr("plugin-grant-http-note", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        RowLayout {
            Layout.fillWidth: true
            Layout.topMargin: Theme.s2
            spacing: Theme.s2
            Item { Layout.fillWidth: true }
            AppButton {
                objectName: "grantCancel"
                text: App.tr("dialog-cancel", App.revision)
                onClicked: grant.close()
            }
            AppButton {
                objectName: "grantAllow"
                kind: "primary"
                text: App.tr("plugin-grant-allow", App.revision)
                onClicked: {
                    App.grantPlugin(grant.pluginName, grant.permission, grant.hosts.join(","))
                    grant.close()
                }
            }
        }
    }

    SettingsPage {
        anchors.fill: parent
        title: App.tr("settings-page-plugins", App.revision)

        Txt {
            text: App.tr("plugins-intro", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        SwitchRow {
            objectName: "masterSwitch"
            Layout.fillWidth: true
            label: App.tr("plugins-switch", App.revision)
            hint: App.tr("plugins-switch-hint", App.revision)
            value: App.pluginsEnabled
            enabled: Util.policyLock(App.policyJson, "plugins_enabled") === null
            onToggledTo: on => App.setPluginsEnabled(on)
        }
        PolicyNote { lockKey: "plugins_enabled" }
        Txt {
            objectName: "unavailable"
            visible: !root.available
            text: App.tr("plugins-unavailable", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        Txt {
            objectName: "folderHint"
            visible: App.pluginsEnabled && root.available
            text: App.tr("plugins-folder-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Txt {
            objectName: "none"
            visible: App.pluginsEnabled && root.available && root.plugins.length === 0
            text: App.tr("plugins-none", App.revision)
            Layout.fillWidth: true
        }
        Repeater {
            model: App.pluginsEnabled ? root.plugins : []
            delegate: Rectangle {
                id: card
                required property var modelData
                objectName: "plugin-" + modelData.name
                Layout.fillWidth: true
                implicitHeight: col.implicitHeight + 2 * Theme.s3
                radius: Theme.radiusM
                color: Theme.card
                border.color: Theme.line
                ColumnLayout {
                    id: col
                    anchors.fill: parent
                    anchors.margins: Theme.s3
                    spacing: Theme.s2
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Theme.s2
                        Txt {
                            objectName: "name"
                            text: card.modelData.name + " " + card.modelData.version
                            font.bold: true
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                        }
                        Txt {
                            objectName: "state"
                            readonly property string st: card.modelData.state
                            text: st === "running" ? App.tr("plugin-state-running", App.revision)
                                : st === "failed" ? App.tr("plugin-state-failed", App.revision)
                                : st === "idle" ? App.tr("plugin-state-idle", App.revision)
                                : App.tr("plugin-state-off", App.revision)
                            color: st === "failed" ? Theme.danger : st === "running" ? Theme.accent : Theme.muted
                            font.bold: true
                            Accessible.name: text
                        }
                    }
                    Txt {
                        visible: card.modelData.description !== ""
                        text: card.modelData.description
                        color: Theme.muted
                        Layout.fillWidth: true
                    }
                    Txt {
                        objectName: "hosts"
                        visible: card.modelData.hosts.length > 0
                        text: App.trArgs("plugin-hosts", JSON.stringify({ hosts: card.modelData.hosts.join(", ") }), App.revision)
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                    SwitchRow {
                        objectName: "enable"
                        Layout.fillWidth: true
                        label: App.tr("plugin-enable", App.revision)
                        hint: App.tr("plugin-enable-hint", App.revision)
                        value: card.modelData.enabled
                        onToggledTo: on => App.setPluginEnabled(card.modelData.name, on)
                    }
                    Repeater {
                        model: card.modelData.declared
                        delegate: RowLayout {
                            id: perm
                            required property var modelData
                            objectName: "perm-" + modelData.id
                            Layout.fillWidth: true
                            spacing: Theme.s2
                            Txt {
                                text: App.tr(root.permKey(perm.modelData.id), App.revision)
                                Layout.fillWidth: true
                            }
                            Txt {
                                objectName: "granted"
                                text: perm.modelData.granted ? App.tr("plugin-granted", App.revision) : App.tr("plugin-not-granted", App.revision)
                                color: Theme.muted
                            }
                            AppButton {
                                objectName: "grantButton"
                                visible: !perm.modelData.granted
                                text: App.tr("plugin-grant", App.revision)
                                Accessible.name: App.tr(root.permKey(perm.modelData.id), App.revision)
                                onClicked: {
                                    grant.pluginName = card.modelData.name
                                    grant.permission = perm.modelData.id
                                    grant.hosts = card.modelData.hosts
                                    grant.open()
                                }
                            }
                            AppButton {
                                objectName: "revokeButton"
                                visible: perm.modelData.granted
                                text: App.tr("plugin-revoke", App.revision)
                                Accessible.name: App.tr(root.permKey(perm.modelData.id), App.revision)
                                onClicked: App.revokePlugin(card.modelData.name, perm.modelData.id)
                            }
                        }
                    }
                    Txt {
                        objectName: "reason"
                        visible: card.modelData.state === "failed"
                        text: card.modelData.reason
                        color: Theme.danger
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                    RowLayout {
                        visible: card.modelData.state === "failed"
                        Layout.fillWidth: true
                        spacing: Theme.s2
                        Txt {
                            objectName: "retryIn"
                            text: card.modelData.retryIn === null
                                ? App.tr("plugin-gave-up", App.revision)
                                : App.trArgs("plugin-retry-in", JSON.stringify({ seconds: card.modelData.retryIn }), App.revision)
                            color: Theme.muted
                            font.pixelSize: Theme.fontSmall
                            Layout.fillWidth: true
                        }
                        AppButton {
                            objectName: "retryButton"
                            text: App.tr("plugin-retry", App.revision)
                            onClicked: App.retryPlugin(card.modelData.name)
                        }
                    }
                    RowLayout {
                        visible: card.modelData.canTest && card.modelData.enabled
                        Layout.fillWidth: true
                        spacing: Theme.s2
                        AppButton {
                            objectName: "testButton"
                            text: App.tr("plugin-test", App.revision)
                            enabled: card.modelData.test.state !== "running"
                            onClicked: App.testPlugin(card.modelData.name)
                        }
                        Txt {
                            objectName: "testResult"
                            readonly property var t: card.modelData.test
                            text: t.state === "running" ? App.tr("plugin-test-running", App.revision)
                                : t.state === "ok" ? App.trArgs("plugin-test-ok", JSON.stringify({ count: t.count, first: t.first }), App.revision)
                                : t.state === "error" ? App.trArgs("plugin-test-error", JSON.stringify({ error: t.error }), App.revision)
                                : App.tr("plugin-test-hint", App.revision)
                            color: Theme.muted
                            font.pixelSize: Theme.fontSmall
                            Layout.fillWidth: true
                        }
                    }
                }
            }
        }
        Repeater {
            model: App.pluginsEnabled ? root.problems : []
            delegate: Txt {
                required property string modelData
                objectName: "problem"
                text: modelData
                color: Theme.warn
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
            }
        }
        AppButton {
            objectName: "rescanButton"
            visible: App.pluginsEnabled && root.available
            text: App.tr("plugins-rescan", App.revision)
            onClicked: App.rescanPlugins()
        }
    }
}
