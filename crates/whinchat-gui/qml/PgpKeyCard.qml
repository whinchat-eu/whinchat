import QtQuick
import QtQuick.Layouts
import eu.whinchat.app
import "PgpUtil.js" as PgpUtil

// One key of the list: names, fingerprint, state and the actions. `own` keys offer to be the
// signing key; contacts' keys offer the verified switch.
Rectangle {
    id: root
    property var key: ({})
    property bool own: false
    property bool current: false
    signal removeRequested
    signal useRequested
    signal verifiedToggled(bool on)

    Layout.fillWidth: true
    implicitHeight: col.implicitHeight + 2 * Theme.s3
    radius: Theme.radiusM
    color: Theme.card
    border.color: Theme.line

    ColumnLayout {
        id: col
        anchors.fill: parent
        anchors.margins: Theme.s3
        spacing: Theme.s1
        Txt {
            text: root.key.user_ids && root.key.user_ids.length > 0 ? root.key.user_ids.join(", ") : App.tr("pgp-key-no-name", App.revision)
            font.bold: true
            elide: Text.ElideRight
            wrapMode: Text.NoWrap
            Layout.fillWidth: true
        }
        Txt {
            text: PgpUtil.spaced(root.key.fingerprint)
            font.family: "monospace"
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
            Accessible.name: App.tr("pgp-fingerprint", App.revision) + " " + text
        }
        Txt {
            text: {
                const parts = [root.key.algorithm, App.tr("pgp-state-" + root.key.state, App.revision)]
                if (root.own)
                    parts.push(App.tr(root.key.kind === "agent" ? "pgp-own-agent" : "pgp-own-software", App.revision))
                else
                    parts.push(App.tr("pgp-source-" + root.key.source, App.revision))
                if (root.own && root.key.locked)
                    parts.push(App.tr("pgp-own-locked", App.revision))
                if (root.current)
                    parts.push(App.tr("pgp-own-current", App.revision))
                return parts.join(" · ")
            }
            color: root.key.state === "valid" ? Theme.muted : Theme.warn
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Txt {
            visible: !root.own && root.key.change_pending === true
            text: App.tr("pgp-key-change-waits", App.revision)
            color: Theme.warn
            font.bold: true
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        SwitchRow {
            visible: !root.own
            Layout.fillWidth: true
            label: App.tr("pgp-key-verified", App.revision)
            hint: App.tr("pgp-key-verified-hint", App.revision)
            value: root.key.trust === "verified"
            onToggledTo: on => root.verifiedToggled(on)
        }
        RowLayout {
            spacing: Theme.s2
            AppButton {
                visible: root.own && !root.current
                text: App.tr("pgp-own-use", App.revision)
                onClicked: root.useRequested()
            }
            AppButton {
                kind: "danger"
                text: App.tr("pgp-key-remove", App.revision)
                Accessible.name: App.tr("pgp-key-remove", App.revision) + " " + PgpUtil.spaced(root.key.fingerprint)
                onClicked: root.removeRequested()
            }
        }
    }
}
