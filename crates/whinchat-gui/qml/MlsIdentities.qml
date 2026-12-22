import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The MLS identities in the key manager (docs/mls.md, docs/keys-and-trust.md): this
// installation's key and, per one-to-one chat, the other side's key with the four levels of
// the key manager and the keys it had before. "Verified" needs an active session: the safety
// number is compared in the chat. A blocked key gets no session.
ColumnLayout {
    id: root
    readonly property var view: parse(Mls.viewJson)
    readonly property var identities: view.identities || []
    spacing: Theme.s2

    function parse(text) {
        try {
            return JSON.parse(text || "{}")
        } catch (e) {
            return {}
        }
    }
    function date(ms) {
        return ms === null || ms === undefined ? "" : new Date(ms).toISOString().slice(0, 10)
    }
    function levelText(level) {
        return App.tr("keys-level-" + level, App.revision)
    }

    Txt {
        text: App.tr("keys-mls-title", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("keys-mls-hint", App.revision) + " " + App.tr("mls-experimental", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        objectName: "mlsOwnKey"
        visible: root.view.own !== undefined && root.view.own !== null
        text: App.tr("keys-mls-own", App.revision) + " " + (root.view.own || "")
        font.family: "monospace"
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        objectName: "mlsNoIdentities"
        visible: root.identities.length === 0
        text: App.tr("keys-mls-empty", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Repeater {
        model: root.identities
        delegate: Rectangle {
            id: card
            required property var modelData
            readonly property string level: modelData.level || "unknown"
            readonly property var history: modelData.history || []
            objectName: "mlsIdentity"
            Layout.fillWidth: true
            implicitHeight: col.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.color: level === "blocked" || modelData.keyChanged === true ? Theme.warn : Theme.line
            Accessible.role: Accessible.Grouping
            Accessible.name: (modelData.title || "") + " " + (modelData.fingerprint || "")

            ColumnLayout {
                id: col
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s1
                Txt {
                    text: card.modelData.title || ""
                    font.bold: true
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                Txt {
                    objectName: "mlsFingerprint"
                    text: card.modelData.fingerprint || ""
                    font.family: "monospace"
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                    Accessible.name: App.tr("pgp-fingerprint", App.revision) + " " + text
                }
                Txt {
                    objectName: "mlsKeyChanged"
                    visible: card.modelData.keyChanged === true
                    text: App.tr("mls-bar-key-changed", App.revision)
                    color: Theme.warn
                    font.bold: true
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                    Accessible.role: Accessible.AlertMessage
                }
                Txt {
                    visible: card.level === "blocked"
                    text: App.tr("keys-mls-blocked-note", App.revision)
                    color: Theme.warn
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                ChoiceRow {
                    objectName: "mlsLevels"
                    Layout.fillWidth: true
                    title: App.tr("keys-level", App.revision)
                    current: card.level
                    // "Verified" only while a session runs: its safety number is what was compared.
                    choices: ["unknown", "seen", "verified", "blocked"]
                        .filter(v => v !== "verified" || card.modelData.phase === "active" || card.level === "verified")
                        .map(v => ({ value: v, label: root.levelText(v) }))
                    onPicked: v => Mls.setLevel(card.modelData.key, v)
                }
                Txt {
                    visible: card.history.length > 0
                    text: App.tr("keys-mls-history", App.revision)
                    font.pixelSize: Theme.fontSmall
                    font.bold: true
                    Layout.fillWidth: true
                }
                Repeater {
                    model: card.history
                    delegate: Txt {
                        required property var modelData
                        objectName: "mlsHistoryEntry"
                        text: root.date(modelData.atMs) + " · " + modelData.fingerprint + " · " + root.levelText(modelData.level)
                        color: Theme.muted
                        font.family: "monospace"
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.Wrap
                        Layout.fillWidth: true
                    }
                }
            }
        }
    }
}
