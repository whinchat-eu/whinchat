import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// One status on the chosen accounts until a time; then each account gets back what it had
// (`Focus.share`). An account that cannot show a status stays greyed out with the reason.
AppDialog {
    id: root
    title: App.tr("shared-status-title", App.revision)
    readonly property var peers: Util.parse(Focus.peersJson)
    readonly property var running: Util.parseObject(Focus.activeJson)
    readonly property var presences: ["available", "busy", "dnd", "away", "brb", "offline"]
    readonly property var untils: ["30m", "1h", "2h", "4h", "tomorrow"]
    property string presence: "busy"
    property string until: "1h"
    // The chosen account ids; only those that can show a status are sent.
    property var chosen: []
    readonly property var usable: chosen.filter(id => peers.some(p => p.account === id && p.state === "ok"))

    function start() {
        presence = "busy"
        until = "1h"
        chosen = peers.filter(p => p.state === "ok").map(p => p.account)
        open()
    }
    function toggle(id, on) {
        const rest = chosen.filter(x => x !== id)
        chosen = on ? rest.concat([id]) : rest
    }
    function apply() {
        if (usable.length === 0)
            return
        Focus.share(presence, JSON.stringify(usable), until)
        close()
    }

    onOpened: (setButton.enabled ? setButton : cancelButton).forceActiveFocus()

    Txt {
        text: App.tr("shared-status-intro", App.revision)
        Layout.fillWidth: true
    }
    ChoiceRow {
        title: App.tr("shared-status-presence", App.revision)
        current: root.presence
        choices: root.presences.map(p => ({ value: p, label: App.tr("presence-" + p, App.revision) }))
        onPicked: v => root.presence = v
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("shared-status-accounts", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    Repeater {
        model: root.peers
        SwitchRow {
            required property var modelData
            readonly property bool can: modelData.state === "ok"
            objectName: "peer-" + modelData.account
            label: modelData.name !== "" ? modelData.name : modelData.account
            hint: can ? "" : App.tr("focus-result-" + modelData.state, App.revision)
            enabled: can
            value: can && root.chosen.indexOf(modelData.account) >= 0
            onToggledTo: on => root.toggle(modelData.account, on)
            Layout.fillWidth: true
        }
    }
    ChoiceRow {
        title: App.tr("shared-status-until", App.revision)
        current: root.until
        choices: root.untils.map(u => ({ value: u, label: App.tr("shared-status-until-" + u, App.revision) }))
        onPicked: v => root.until = v
        Layout.fillWidth: true
    }
    Txt {
        objectName: "replaces"
        visible: root.running !== null && !root.running.ending
        text: root.running === null ? ""
            : root.running.shared ? App.tr("shared-status-replaces-shared", App.revision)
            : App.trArgs("shared-status-replaces-focus", JSON.stringify({ name: root.running.name }), App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        spacing: Theme.s2
        Item { Layout.fillWidth: true }
        AppButton {
            id: cancelButton
            text: App.tr("dialog-cancel", App.revision)
            onClicked: root.close()
        }
        AppButton {
            id: setButton
            kind: "primary"
            text: App.tr("shared-status-set", App.revision)
            enabled: root.usable.length > 0
            onClicked: root.apply()
        }
    }
}
