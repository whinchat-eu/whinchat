import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The busy blocker of one account (the source): per other account that offers a calendar, an
// optional mirror of this account's appointment times as details-free "Busy" blocks, and on top
// of it the automatic mirroring. Both are off until switched on; the second asks first, with a
// warning and a preview of what it would do. Shows the row of AccountsModel it is given (`model`).
ColumnLayout {
    id: root
    required property var model
    readonly property string accountId: model.accountId
    readonly property var pairs: parsePairs(Calendar.pairsJson).filter(p => p.source === root.accountId)
    // The accounts this one can mirror to, in order; replaced only when the list changes.
    property var targets: []
    onPairsChanged: {
        const t = pairs.map(p => p.target)
        if (t.join("|") !== targets.join("|"))
            targets = t
    }
    // The pair the confirmation is about.
    property string askTarget: ""
    readonly property var asked: pairs.find(p => p.target === askTarget) || null
    // The question before the automatic mirroring is switched on (the tests answer it).
    readonly property alias confirmDialog: confirm

    // Whether editing appointments is allowed for this account, and whether it could work.
    readonly property var editInfo: parseEdit(Calendar.editJson)[root.accountId] || ({})

    visible: model.capCalendar
    spacing: Theme.s3

    function parseEdit(json) {
        try {
            const v = JSON.parse(json)
            return v && v.accounts ? v.accounts : ({})
        } catch (e) {
            return ({})
        }
    }

    function parsePairs(json) {
        try {
            const v = JSON.parse(json)
            return Array.isArray(v) ? v : []
        } catch (e) {
            return []
        }
    }
    function closePopups() {
        confirm.close()
    }
    function statusText(p) {
        const s = p.status
        if (!s)
            return ""
        const n = { create: s.create, update: s.update, delete: s.delete }
        if (s.state === "running")
            return App.tr("calsync-running", App.revision)
        if (s.state === "stopped")
            return App.tr("calsync-stop-" + s.stop, App.revision)
        const text = App.trArgs(s.dry ? "calsync-dry-result" : "calsync-last-result", JSON.stringify(n), App.revision)
        return s.failed > 0 ? text + " " + App.trArgs("calsync-failed", JSON.stringify({ n: s.failed }), App.revision) : text
    }
    function previewText() {
        const p = asked
        if (!p || !p.status || p.status.state !== "done" || !p.status.dry)
            return App.tr("calsync-confirm-wait", App.revision)
        return App.trArgs("calsync-confirm-preview", JSON.stringify({ create: p.status.create, target: p.targetLabel }), App.revision)
    }

    ConfirmDialog {
        id: confirm
        title: App.tr("calsync-confirm-title", App.revision)
        message: App.tr("calendar-sync-warning", App.revision) + "\n\n" + root.previewText()
        confirmText: App.tr("calsync-confirm-yes", App.revision)
        danger: true
        onConfirmed: Calendar.setRealtime(root.accountId, root.askTarget, true, true)
    }

    // Writing appointments from the calendar view: off until switched on here.
    Txt {
        text: App.tr("calendar-edit-heading", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    SwitchRow {
        id: editSwitch
        Layout.fillWidth: true
        enabled: root.editInfo.canWrite === true || root.editInfo.allowed === true
        label: App.tr("calendar-edit-allow", App.revision)
        hint: App.tr("calendar-edit-allow-hint", App.revision)
        value: root.editInfo.allowed === true
        onToggledTo: on => Calendar.setEditAllowed(root.accountId, on)
    }
    Txt {
        visible: root.editInfo.canWrite === false
        color: Theme.warn
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        text: root.editInfo.scope
            ? App.trArgs("calendar-edit-needs-write-scope", JSON.stringify({ scope: root.editInfo.scope }), App.revision)
            : App.tr("calendar-edit-needs-write", App.revision)
    }
    Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.line }

    Txt {
        text: App.tr("calsync-title", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("calsync-intro", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("calsync-explain", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Repeater {
        // Only the set of accounts: a change of a switch or of a status must not
        // replace the controls (the focus would be lost).
        model: root.targets
        delegate: ColumnLayout {
            id: card
            required property string modelData
            readonly property var pair: root.pairs.find(p => p.target === modelData) || ({})
            readonly property bool usable: card.pair.canWrite && !card.pair.off
            Layout.fillWidth: true
            spacing: Theme.s2

            RowLayout {
                spacing: Theme.s2
                Rectangle {
                    Layout.preferredWidth: Theme.px(12)
                    Layout.preferredHeight: Theme.px(12)
                    radius: width / 2
                    color: card.pair.targetColor
                }
                Txt {
                    text: App.trArgs("calsync-pair-title", JSON.stringify({ target: card.pair.targetLabel }), App.revision)
                    font.bold: true
                    Layout.fillWidth: true
                    Accessible.role: Accessible.Heading
                }
            }
            Txt {
                visible: !card.pair.canWrite
                color: Theme.warn
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
                text: card.pair.writeScope !== ""
                    ? App.trArgs("calsync-needs-write-scope", JSON.stringify({ target: card.pair.targetLabel, scope: card.pair.writeScope }), App.revision)
                    : App.trArgs("calsync-needs-write", JSON.stringify({ target: card.pair.targetLabel }), App.revision)
            }
            Txt {
                visible: card.pair.off
                text: App.tr("calsync-off", App.revision)
                color: Theme.warn
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
            }
            SwitchRow {
                Layout.fillWidth: true
                enabled: card.usable || card.pair.busyBlock
                label: App.trArgs("calsync-busy", JSON.stringify({ target: card.pair.targetLabel }), App.revision)
                hint: App.tr("calendar-mirror-notice", App.revision)
                value: card.pair.busyBlock
                onToggledTo: on => Calendar.setBusyBlock(root.accountId, card.pair.target, on)
            }
            SwitchRow {
                visible: card.pair.busyBlock
                Layout.fillWidth: true
                enabled: card.usable || card.pair.realtime
                label: App.tr("calsync-realtime", App.revision)
                hint: App.tr("calsync-realtime-hint", App.revision)
                value: card.pair.realtime
                onToggledTo: on => {
                    if (!on) {
                        Calendar.setRealtime(root.accountId, card.pair.target, false, false)
                        return
                    }
                    root.askTarget = card.pair.target
                    Calendar.dryRun(root.accountId, card.pair.target)
                    root.confirmDialog.open()
                }
            }
            Flow {
                spacing: Theme.s2
                Layout.fillWidth: true
                AppButton {
                    text: App.tr("calsync-dry-run", App.revision)
                    enabled: card.usable
                    onClicked: Calendar.dryRun(root.accountId, card.pair.target)
                }
                AppButton {
                    visible: card.pair.busyBlock
                    text: App.tr("calsync-run-now", App.revision)
                    enabled: card.usable
                    onClicked: Calendar.mirrorNow(root.accountId, card.pair.target)
                }
            }
            Txt {
                visible: text !== ""
                text: root.statusText(card.pair)
                color: card.pair.status && card.pair.status.state === "stopped" ? Theme.warn : Theme.muted
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
                Accessible.role: Accessible.StaticText
                Accessible.name: text
            }
        }
    }
    Txt {
        visible: root.pairs.length === 0
        text: App.tr("calendar-no-accounts", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
}
