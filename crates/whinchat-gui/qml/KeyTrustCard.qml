import QtQuick
import QtQuick.Layouts
import eu.whinchat.app
import "PgpUtil.js" as PgpUtil

// One key of the key manager: names, fingerprint in groups, origin, dates, state and the
// actions. A contact's key carries the four trust levels; an own key the actions on its
// secret part (renew, revoke, back up). Every button has an accessible name with the
// fingerprint, so a screen reader can tell the cards apart.
Rectangle {
    id: root
    property var key: ({})
    property bool own: false
    property bool current: false
    signal levelPicked(string level)
    signal verifyRequested
    signal exportRequested
    signal copyRequested
    signal formRequested(string mode)
    signal useRequested
    signal removeRequested

    readonly property string fp: PgpUtil.spaced(key.fingerprint)
    readonly property bool software: own && key.kind === "software"
    readonly property bool problem: key.state !== undefined && key.state !== "valid"
    readonly property string level: key.trust || "unknown"

    function date(ms) {
        return ms === null || ms === undefined ? "" : new Date(ms).toISOString().slice(0, 10)
    }
    function named(textKey) {
        return App.tr(textKey, App.revision) + " " + root.fp
    }

    Layout.fillWidth: true
    implicitHeight: col.implicitHeight + 2 * Theme.s3
    radius: Theme.radiusM
    color: Theme.card
    border.color: root.level === "blocked" || root.key.change_pending === true ? Theme.warn : Theme.line
    Accessible.role: Accessible.Grouping
    Accessible.name: (key.user_ids && key.user_ids.length > 0 ? key.user_ids[0] : App.tr("pgp-key-no-name", App.revision)) + " " + fp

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
            objectName: "fingerprint"
            text: root.fp
            font.family: "monospace"
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
            Accessible.name: App.tr("pgp-fingerprint", App.revision) + " " + text
        }
        Txt {
            objectName: "facts"
            text: {
                const parts = [root.key.algorithm, App.tr("pgp-state-" + root.key.state, App.revision)]
                if (root.own)
                    parts.push(App.tr(root.key.kind === "agent" ? "pgp-own-agent" : "pgp-own-software", App.revision))
                else
                    parts.push(App.tr("keys-origin", App.revision) + ": " + App.tr("pgp-source-" + root.key.source, App.revision))
                parts.push(App.tr("keys-created", App.revision) + " " + root.date(root.key.created_ms))
                parts.push(root.key.expires_ms ? App.tr("keys-expires", App.revision) + " " + root.date(root.key.expires_ms) : App.tr("keys-no-expiry", App.revision))
                if (root.own && root.key.locked)
                    parts.push(App.tr("pgp-own-locked", App.revision))
                if (root.current)
                    parts.push(App.tr("pgp-own-current", App.revision))
                return parts.join(" · ")
            }
            color: root.problem ? Theme.warn : Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Txt {
            objectName: "changeWarning"
            visible: !root.own && root.key.change_pending === true
            text: App.tr(root.level === "verified" ? "keys-change-verified" : "pgp-key-change-waits", App.revision)
            color: Theme.warn
            font.bold: true
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        Txt {
            visible: root.level === "blocked"
            text: App.tr("keys-blocked-note", App.revision)
            color: Theme.warn
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        ChoiceRow {
            objectName: "levels"
            visible: !root.own
            Layout.fillWidth: true
            title: App.tr("keys-level", App.revision)
            current: root.level
            choices: [
                { value: "unknown", label: App.tr("keys-level-unknown", App.revision) },
                { value: "seen", label: App.tr("keys-level-seen", App.revision) },
                { value: "verified", label: App.tr("keys-level-verified", App.revision) },
                { value: "blocked", label: App.tr("keys-level-blocked", App.revision) }
            ]
            onPicked: v => root.levelPicked(v)
        }
        Flow {
            Layout.fillWidth: true
            spacing: Theme.s2
            AppButton {
                text: App.tr("keys-verify", App.revision)
                Accessible.name: root.named("keys-verify")
                onClicked: root.verifyRequested()
            }
            AppButton {
                visible: root.own && !root.current
                text: App.tr("pgp-own-use", App.revision)
                Accessible.name: root.named("pgp-own-use")
                onClicked: root.useRequested()
            }
            AppButton {
                text: App.tr("keys-export", App.revision)
                Accessible.name: root.named("keys-export")
                onClicked: root.exportRequested()
            }
            AppButton {
                text: App.tr("keys-copy", App.revision)
                Accessible.name: root.named("keys-copy")
                onClicked: root.copyRequested()
            }
            AppButton {
                visible: root.software
                text: App.tr("keys-renew", App.revision)
                Accessible.name: root.named("keys-renew")
                onClicked: root.formRequested("renew")
            }
            AppButton {
                visible: root.software
                text: App.tr("keys-backup", App.revision)
                Accessible.name: root.named("keys-backup")
                onClicked: root.formRequested("backup")
            }
            AppButton {
                visible: root.software && root.key.state !== "revoked"
                kind: "danger"
                text: App.tr("keys-revoke", App.revision)
                Accessible.name: root.named("keys-revoke")
                onClicked: root.formRequested("revoke")
            }
            AppButton {
                kind: "danger"
                text: App.tr("pgp-key-remove", App.revision)
                Accessible.name: root.named("pgp-key-remove")
                onClicked: root.removeRequested()
            }
        }
    }
}
