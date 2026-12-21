import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "PgpUtil.js" as PgpUtil

// The OpenPGP switch of one conversation, next to the composer: a labelled button that says
// whether the messages of this conversation are encrypted, and a popup to choose the keys.
// Encryption is off for every conversation until it is switched on here.
Item {
    id: root
    // The conversation key, `account|conversation`, as the composer's draft key.
    property string conversation
    property bool usable: true
    readonly property var view: PgpUtil.parse(Pgp.viewJson)
    readonly property var conv: view.convs && view.convs[conversation] ? view.convs[conversation] : ({ enabled: false, recipients: [], sign: true, hint: false })
    readonly property var own: view.own || []
    readonly property var contacts: (view.contacts || []).filter(c => c.can_encrypt === true)
    readonly property var chosen: (conv.recipients || []).map(r => r.fingerprint)
    readonly property bool active: conv.enabled === true
    // What was set for this conversation; the global default when it was not.
    readonly property string signMode: conv.sign_override === true ? "on" : (conv.sign_override === false ? "off" : "default")
    readonly property bool ready: own.length > 0 && chosen.length > 0

    visible: Pgp.enabled
    implicitWidth: visible ? button.implicitWidth : 0
    implicitHeight: Theme.control

    function save(enabled, list, sign) {
        Pgp.setConversation(conversation, enabled, JSON.stringify(list), sign)
    }

    AppButton {
        id: button
        anchors.fill: parent
        kind: root.active ? "primary" : "ghost"
        enabled: root.usable && root.conversation !== ""
        text: App.tr(root.active ? "pgp-composer-on" : "pgp-composer-off", App.revision)
        Accessible.name: App.tr(root.active ? "pgp-composer-on-hint" : "pgp-composer-off-hint", App.revision)
        onClicked: popup.opened ? popup.close() : popup.open()
    }
    Popup {
        id: popup
        y: -height - Theme.s2
        width: Theme.px(380)
        padding: Theme.s3
        modal: false
        focus: true
        closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutside
        background: Rectangle {
            radius: Theme.radiusL
            color: Theme.panel
            border.color: Theme.line
        }
        contentItem: ColumnLayout {
            spacing: Theme.s2
            Txt {
                text: App.tr("pgp-composer-title", App.revision)
                font.bold: true
                Layout.fillWidth: true
            }
            Txt {
                text: App.tr("pgp-composer-experimental", App.revision)
                color: Theme.warn
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
            }
            SwitchRow {
                Layout.fillWidth: true
                label: App.tr("pgp-composer-switch", App.revision)
                hint: App.tr("pgp-composer-switch-hint", App.revision)
                value: root.active
                onToggledTo: on => root.save(on, root.chosen, root.signMode)
            }
            Txt {
                visible: root.own.length === 0
                text: App.tr("pgp-composer-no-own", App.revision)
                color: Theme.warn
                Layout.fillWidth: true
            }
            Txt {
                visible: root.own.length > 0 && root.contacts.length === 0
                text: App.tr("pgp-composer-no-contacts", App.revision)
                color: Theme.muted
                Layout.fillWidth: true
            }
            Txt {
                visible: root.contacts.length > 0
                text: App.tr("pgp-composer-recipients", App.revision)
                font.bold: true
                Layout.fillWidth: true
            }
            Repeater {
                model: root.contacts
                delegate: SwitchRow {
                    required property var modelData
                    Layout.fillWidth: true
                    label: modelData.user_ids && modelData.user_ids.length > 0 ? modelData.user_ids[0] : PgpUtil.spaced(modelData.fingerprint)
                    hint: (modelData.trust === "verified" ? App.tr("pgp-composer-verified", App.revision) : App.tr("pgp-composer-unverified", App.revision))
                        + (modelData.change_pending ? " · " + App.tr("pgp-key-change-waits", App.revision) : "")
                    value: root.chosen.indexOf(modelData.fingerprint) >= 0
                    onToggledTo: on => root.save(root.active,
                        on ? root.chosen.concat([modelData.fingerprint]) : root.chosen.filter(f => f !== modelData.fingerprint),
                        root.signMode)
                }
            }
            SwitchRow {
                visible: root.own.length > 0
                Layout.fillWidth: true
                label: App.tr("pgp-composer-sign", App.revision)
                value: root.conv.sign === true
                onToggledTo: on => root.save(root.active, root.chosen, on ? "on" : "off")
            }
            Txt {
                visible: root.active && !root.ready
                text: App.tr("pgp-composer-not-ready", App.revision)
                color: Theme.warn
                Layout.fillWidth: true
                Accessible.role: Accessible.AlertMessage
            }
            Txt {
                visible: root.conv.hint === true
                text: App.tr("pgp-composer-hint", App.revision)
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
            }
            AppButton {
                kind: "ghost"
                text: App.tr("pgp-composer-settings", App.revision)
                onClicked: {
                    popup.close()
                    Window.window.openSettings("pgp")
                }
            }
        }
    }
}
