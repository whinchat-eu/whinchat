import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// One focus profile: what it publishes, what it mutes, what still notifies, when it ends and
// when it starts by itself. Every change goes out as the whole profile through `Focus.saveProfile`.
Rectangle {
    id: root
    property var profile: ({ id: "", name: "", presence: null, accounts: [], muteAccounts: [], muteAreas: [],
                              muteConversations: [], policy: "all", autoEndMinutes: 0, schedule: [] })
    readonly property bool running: Focus.activeId === profile.id
    readonly property var active: Util.parseObject(Focus.activeJson)
    readonly property var presences: ["", "available", "busy", "dnd", "away", "brb", "offline"]
    readonly property bool allAccounts: profile.accounts.length === 0

    implicitHeight: col.implicitHeight + 2 * Theme.s3
    radius: Theme.radiusM
    color: Theme.card
    border.color: running ? Theme.accent : Theme.line
    border.width: running ? 2 : 1

    function save(patch) {
        Focus.saveProfile(JSON.stringify(Object.assign({}, profile, patch)))
    }
    function toggled(list, value, on) {
        const out = list.filter(x => x !== value)
        if (on)
            out.push(value)
        return out
    }
    function presenceLabel(p) {
        return p === "" ? App.tr("focus-presence-keep", App.revision) : App.tr("presence-" + p, App.revision)
    }
    function resultText(state) {
        return App.tr("focus-result-" + state, App.revision)
    }

    ColumnLayout {
        id: col
        anchors.fill: parent
        anchors.margins: Theme.s3
        spacing: Theme.s3

        RowLayout {
            spacing: Theme.s2
            CommitField {
                Layout.fillWidth: true
                value: root.profile.name
                Accessible.name: App.tr("focus-name", App.revision)
                onCommitted: t => root.save({ name: t })
            }
            AppButton {
                visible: !root.running
                kind: "primary"
                text: App.tr("focus-start", App.revision)
                onClicked: Focus.start(root.profile.id, 0)
            }
            AppButton {
                visible: root.running
                text: App.tr("focus-end", App.revision)
                onClicked: Focus.end()
            }
            IconButton {
                glyph: "trash"
                tip: App.tr("focus-delete", App.revision)
                onClicked: Focus.deleteProfile(root.profile.id)
            }
        }

        // What the status shows.
        ChoiceRow {
            Layout.fillWidth: true
            title: App.tr("focus-presence", App.revision)
            current: root.profile.presence || ""
            choices: root.presences.map(p => ({ value: p, label: root.presenceLabel(p) }))
            onPicked: v => root.save({ presence: v === "" ? null : v })
        }
        Txt {
            text: App.tr("focus-presence-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        ColumnLayout {
            visible: (root.profile.presence || "") !== ""
            spacing: Theme.s1
            Layout.fillWidth: true
            SwitchRow {
                Layout.fillWidth: true
                label: App.tr("focus-all-accounts", App.revision)
                value: root.allAccounts
                onToggledTo: on => root.save({ accounts: on ? [] : [AccountsModel.idAt(0)].filter(x => x !== "") })
            }
            Repeater {
                model: root.allAccounts ? null : AccountsModel
                delegate: SwitchRow {
                    required property var model
                    Layout.fillWidth: true
                    label: model.label
                    value: root.profile.accounts.indexOf(model.accountId) >= 0
                    onToggledTo: on => {
                        const list = root.toggled(root.profile.accounts, model.accountId, on)
                        // The last one stays: an empty list would mean all accounts.
                        if (list.length > 0)
                            root.save({ accounts: list })
                    }
                }
            }
        }
        // How it went on each account, while the profile is on.
        Repeater {
            model: root.running && root.active ? root.active.results : []
            delegate: Txt {
                required property var modelData
                text: modelData.account + ": " + root.resultText(modelData.state)
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
            }
        }

        // What still notifies.
        ChoiceRow {
            Layout.fillWidth: true
            title: App.tr("focus-policy", App.revision)
            current: root.profile.policy
            choices: [
                { value: "all", label: App.tr("focus-policy-all", App.revision) },
                { value: "alarm", label: App.tr("focus-policy-alarm", App.revision) },
                { value: "none", label: App.tr("focus-policy-none", App.revision) }
            ]
            onPicked: v => root.save({ policy: v })
        }
        Txt {
            objectName: "policyHint"
            // "Do not disturb" holds back everything but the alarm, whatever the policy says.
            text: App.tr("focus-policy-hint-" + root.profile.policy
                + (root.profile.policy === "all" && root.profile.presence === "dnd" ? "-dnd" : ""), App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        ColumnLayout {
            visible: root.profile.policy === "all"
            spacing: Theme.s1
            Layout.fillWidth: true
            Txt {
                text: App.tr("focus-mute", App.revision)
                font.bold: true
            }
            Repeater {
                model: AccountsModel
                delegate: SwitchRow {
                    required property var model
                    Layout.fillWidth: true
                    label: App.trArgs("focus-mute-account", JSON.stringify({ name: model.label }), App.revision)
                    value: root.profile.muteAccounts.indexOf(model.accountId) >= 0
                    onToggledTo: on => root.save({ muteAccounts: root.toggled(root.profile.muteAccounts, model.accountId, on) })
                }
            }
            Repeater {
                model: AreasModel
                delegate: SwitchRow {
                    required property var model
                    Layout.fillWidth: true
                    label: App.trArgs("focus-mute-area", JSON.stringify({ name: model.name }), App.revision)
                    value: root.profile.muteAreas.indexOf(model.areaId) >= 0
                    onToggledTo: on => root.save({ muteAreas: root.toggled(root.profile.muteAreas, model.areaId, on) })
                }
            }
            Txt {
                text: App.trArgs("focus-mute-conversations", JSON.stringify({ n: root.profile.muteConversations.length }), App.revision)
                color: Theme.muted
            }
            Flow {
                Layout.fillWidth: true
                spacing: Theme.s2
                AppButton {
                    enabled: App.currentKey !== "" && root.profile.muteConversations.indexOf(App.currentKey) < 0
                    text: App.tr("focus-mute-current", App.revision)
                    onClicked: root.save({ muteConversations: root.toggled(root.profile.muteConversations, App.currentKey, true) })
                }
                AppButton {
                    enabled: root.profile.muteConversations.length > 0
                    text: App.tr("focus-mute-clear", App.revision)
                    onClicked: root.save({ muteConversations: [] })
                }
            }
        }

        // When it ends, when it starts.
        RowLayout {
            spacing: Theme.s2
            Txt { text: App.tr("focus-auto-end", App.revision) }
            CommitField {
                implicitWidth: Theme.px(84)
                value: String(root.profile.autoEndMinutes)
                horizontalAlignment: TextInput.AlignHCenter
                Accessible.name: App.tr("focus-auto-end", App.revision)
                onCommitted: t => {
                    if (/^\d{1,5}$/.test(t))
                        root.save({ autoEndMinutes: parseInt(t) })
                }
            }
            Txt {
                text: App.tr("focus-auto-end-unit", App.revision)
                color: Theme.muted
            }
        }
        Txt {
            text: App.tr("focus-schedule", App.revision)
            font.bold: true
        }
        Txt {
            text: App.tr("focus-schedule-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        ScheduleEditor {
            Layout.fillWidth: true
            direct: false
            rules: root.profile.schedule
            onSaved: list => root.save({ schedule: list })
        }
    }
}
