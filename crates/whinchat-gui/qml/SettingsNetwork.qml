import QtQuick
import QtQuick.Dialogs
import QtQuick.Layouts
import eu.whinchat.app

// Network: certificate authorities of your own (added to the system's, never instead of them)
// and a proxy. `App.netJson` is described in docs/gui-contract.md.
SettingsPage {
    id: root
    readonly property var view: Util.parseObject(App.netJson) || ({})
    readonly property var authorities: view.ca || []
    property string mode: view.mode || "system"
    readonly property bool manual: mode === "manual"
    readonly property bool plainWithUser: manual && user.text !== "" && url.text.indexOf("https://") !== 0

    title: App.tr("settings-page-network", App.revision)

    function localPath(u) {
        return decodeURIComponent(u.toString().replace(/^file:\/\//, ""))
    }
    function save() {
        App.setProxy(root.mode, url.text, user.text, password.text, noProxy.text)
        password.text = ""
    }

    Component {
        id: caDialog
        FileDialog {
            fileMode: FileDialog.OpenFile
            title: App.tr("net-ca-choose", App.revision)
            onAccepted: {
                App.addCaFile(root.localPath(selectedFile))
                destroy()
            }
            onRejected: destroy()
        }
    }

    Txt {
        visible: (root.view.error || "") !== ""
        objectName: "netError"
        text: App.tr(root.view.error || "net-error-write", App.revision)
        color: Theme.danger
        Layout.fillWidth: true
    }

    Txt {
        text: App.tr("net-ca-title", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("net-ca-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Repeater {
        model: root.authorities
        delegate: RowLayout {
            required property var modelData
            Layout.fillWidth: true
            spacing: Theme.s2
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 2
                Txt {
                    objectName: "caLabel"
                    text: modelData.label
                    font.bold: true
                    Layout.fillWidth: true
                }
                Txt {
                    objectName: "caFingerprint"
                    text: modelData.fp
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.WrapAnywhere
                    Layout.fillWidth: true
                }
            }
            AppButton {
                text: App.tr("net-ca-remove", App.revision)
                onClicked: App.removeCa(modelData.fp)
            }
        }
    }
    Txt {
        visible: root.authorities.length === 0
        text: App.tr("net-ca-none", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    AppButton {
        objectName: "caAdd"
        text: App.tr("net-ca-add", App.revision)
        onClicked: caDialog.createObject(root).open()
    }

    Txt {
        objectName: "netProxyTitle"
        text: App.tr("net-proxy-title", App.revision)
        font.bold: true
        Layout.topMargin: Theme.s3
        Layout.fillWidth: true
    }
    ChoiceRow {
        Layout.fillWidth: true
        title: App.tr("net-proxy-mode", App.revision)
        current: root.mode
        choices: ["system", "direct", "manual"].map(v => ({ value: v, label: App.tr("net-proxy-mode-" + v, App.revision) }))
        onPicked: v => {
            root.mode = v
            if (v !== "manual")
                root.save()
        }
    }
    Txt {
        visible: root.mode === "system"
        text: (root.view.systemProxy || "") !== ""
            ? App.trArgs("net-proxy-system-set", JSON.stringify({ proxy: root.view.systemProxy }), App.revision)
            : App.tr("net-proxy-system-none", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    ColumnLayout {
        visible: root.manual
        Layout.fillWidth: true
        spacing: Theme.s2
        Txt {
            text: App.tr("net-proxy-url", App.revision)
            Layout.fillWidth: true
        }
        InputField {
            id: url
            objectName: "proxyUrl"
            Layout.fillWidth: true
            text: root.view.url || ""
            placeholderText: App.tr("net-proxy-url-example", App.revision)
        }
        Txt {
            text: App.tr("net-proxy-user", App.revision)
            Layout.fillWidth: true
        }
        InputField {
            id: user
            objectName: "proxyUser"
            Layout.fillWidth: true
            text: root.view.user || ""
        }
        Txt {
            text: App.tr("net-proxy-password", App.revision)
            Layout.fillWidth: true
        }
        InputField {
            id: password
            objectName: "proxyPassword"
            Layout.fillWidth: true
            echoMode: TextInput.Password
            placeholderText: root.view.hasPassword ? App.tr("net-proxy-password-kept", App.revision) : ""
        }
        Txt {
            objectName: "proxyPlainWarning"
            visible: root.plainWithUser
            text: App.tr("net-proxy-plain-warning", App.revision)
            color: Theme.danger
            Layout.fillWidth: true
        }
        Txt {
            text: App.tr("net-proxy-no-proxy", App.revision)
            Layout.fillWidth: true
        }
        InputField {
            id: noProxy
            objectName: "proxyNoProxy"
            Layout.fillWidth: true
            text: root.view.noProxy || ""
            placeholderText: App.tr("net-proxy-no-proxy-example", App.revision)
        }
        AppButton {
            objectName: "proxySave"
            kind: "primary"
            enabled: !root.plainWithUser
            text: App.tr("net-proxy-save", App.revision)
            onClicked: root.save()
        }
    }
    Txt {
        text: App.tr("net-paths-title", App.revision)
        font.bold: true
        Layout.topMargin: Theme.s3
        Layout.fillWidth: true
    }
    Repeater {
        model: root.view.paths || []
        delegate: RowLayout {
            required property var modelData
            Layout.fillWidth: true
            Txt {
                text: App.tr("net-path-" + modelData.id, App.revision)
                Layout.fillWidth: true
            }
            Txt {
                objectName: "netPathVia"
                text: App.tr("net-via-" + modelData.via, App.revision)
                color: modelData.via === "refused" ? Theme.danger : Theme.muted
            }
        }
    }
    Txt {
        text: App.tr("net-proxy-note", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
}
