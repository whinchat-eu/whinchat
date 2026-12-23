import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The switch of the Whinchat-to-Whinchat encryption (MLS, EXPERIMENTAL, off by default,
// docs/mls.md), on the OpenPGP page. A policy can forbid it or require it; then the switch
// shows the managed value and cannot be changed.
ColumnLayout {
    id: root
    readonly property var view: { try { return JSON.parse(Mls.viewJson || "{}") } catch (e) { return {} } }
    readonly property bool managed: view.rule === "forbidden" || view.rule === "required"
    spacing: Theme.s2

    Txt {
        text: App.tr("mls-settings-title", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("mls-settings-intro", App.revision)
        color: Theme.muted
        wrapMode: Text.Wrap
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("mls-experimental", App.revision)
        color: Theme.warn
        wrapMode: Text.Wrap
        Layout.fillWidth: true
    }
    SwitchRow {
        objectName: "mlsSwitch"
        Layout.fillWidth: true
        enabled: !root.managed
        label: App.tr("mls-enable", App.revision)
        hint: App.tr(root.managed ? "mls-enable-managed" : "mls-enable-hint", App.revision)
        value: Mls.enabled
        onToggledTo: on => Mls.switchOn(on)
    }
    // A lost state refuses plain text until the person starts again; the bar of a chat offers it
    // only in a one-to-one chat with the feature on, so it is here too.
    Txt {
        visible: root.view.status === "unreadable"
        text: App.tr("mls-bar-unreadable", App.revision)
        color: Theme.warn
        wrapMode: Text.Wrap
        Layout.fillWidth: true
    }
    AppButton {
        objectName: "mlsForgetUnreadable"
        visible: root.view.status === "unreadable"
        text: App.tr("mls-forget-unreadable", App.revision)
        onClicked: forgetDialog.open()
    }
    ConfirmDialog {
        id: forgetDialog
        objectName: "mlsForgetDialog"
        title: App.tr("mls-forget-title", App.revision)
        message: App.tr("mls-forget-body", App.revision)
        confirmText: App.tr("mls-forget-unreadable", App.revision)
        danger: true
        onConfirmed: Mls.forgetUnreadable()
    }
    Txt {
        visible: root.view.status === "memory" && Mls.enabled
        text: App.tr("mls-status-memory", App.revision)
        color: Theme.warn
        wrapMode: Text.Wrap
        Layout.fillWidth: true
    }
}
