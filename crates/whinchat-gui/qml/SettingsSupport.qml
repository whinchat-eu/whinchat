import QtQuick
import QtQuick.Dialogs
import QtQuick.Layouts
import eu.whinchat.app

// Help: the support bundle. It is made on this computer, holds no messages and no secrets,
// lists every file with its size, and is never sent anywhere by Whinchat.
SettingsPage {
    id: root
    readonly property var result: Util.parseObject(App.supportJson) || ({})
    property bool includeHosts: false

    title: App.tr("settings-page-support", App.revision)

    function localPath(url) {
        return decodeURIComponent(url.toString().replace(/^file:\/\//, ""))
    }

    Component {
        id: folderDialog
        FolderDialog {
            title: App.tr("support-choose-folder", App.revision)
            onAccepted: {
                App.writeSupportBundle(root.localPath(selectedFolder), root.includeHosts)
                destroy()
            }
            onRejected: destroy()
        }
    }

    Txt {
        text: App.tr("support-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("support-contents", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    SwitchRow {
        objectName: "supportHosts"
        Layout.fillWidth: true
        label: App.tr("support-include-hosts", App.revision)
        hint: App.tr("support-include-hosts-hint", App.revision)
        value: root.includeHosts
        onToggledTo: on => root.includeHosts = on
    }
    AppButton {
        objectName: "supportCreate"
        text: App.tr("support-create", App.revision)
        onClicked: folderDialog.createObject(root).open()
    }
    Txt {
        objectName: "supportDone"
        visible: root.result.state === "done"
        text: App.trArgs("support-done", JSON.stringify({ name: root.result.name || "" }), App.revision)
        Layout.fillWidth: true
    }
    Txt {
        objectName: "supportFailed"
        visible: root.result.state === "failed"
        text: App.tr("support-failed", App.revision)
        color: Theme.danger
        Layout.fillWidth: true
    }
}
