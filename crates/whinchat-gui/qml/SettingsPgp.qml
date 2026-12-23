import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Dialogs
import QtQuick.Layouts
import eu.whinchat.app
import "PgpUtil.js" as PgpUtil

// OpenPGP messages (EXPERIMENTAL): the master switch, own keys, contacts' keys, lookups.
SettingsPage {
    id: root
    readonly property var view: PgpUtil.parse(Pgp.viewJson)
    readonly property var config: view.config || ({})
    readonly property var pending: view.pending || []
    readonly property var notice: view.notice || null
    readonly property bool on: view.enabled === true
    readonly property bool locked: view.locked === true
    property string importKind: "public"
    signal keysRequested

    title: App.tr("settings-page-pgp", App.revision)

    function closePopups() {
        changeDialog.close()
        pasteDialog.close()
        removeDialog.close()
    }
    function chooseFile(kind) {
        importKind = kind
        fileDialog.createObject(root).open()
    }
    function noticeText(n) {
        const args = JSON.stringify({ count: n.count || 0, email: n.detail || "" })
        return App.trArgs("pgp-notice-" + n.kind, args, App.revision)
    }
    onPendingChanged: if (pending.length > 0 && notice && notice.kind === "key-change") {
        changeDialog.change = pending[0]
        changeDialog.open()
    }

    Component {
        id: fileDialog
        FileDialog {
            fileMode: FileDialog.OpenFile
            title: App.tr("pgp-choose-file", App.revision)
            onAccepted: {
                Pgp.importFile(PgpUtil.localPath(selectedFile), root.importKind)
                destroy()
            }
            onRejected: destroy()
        }
    }
    PgpKeyChangeDialog {
        id: changeDialog
    }
    ConfirmDialog {
        id: removeDialog
        property string fingerprint
        property bool own: false
        title: App.tr("pgp-remove-title", App.revision)
        message: App.tr(own ? "pgp-remove-own-text" : "pgp-remove-text", App.revision)
        confirmText: App.tr("pgp-key-remove", App.revision)
        danger: true
        onConfirmed: own ? Pgp.removeOwn(fingerprint) : Pgp.removeContact(fingerprint)
    }
    AppDialog {
        id: pasteDialog
        title: App.tr("pgp-paste-title", App.revision)
        preferredWidth: Theme.px(520)
        onAboutToShow: pasteField.clear()
        Txt {
            text: App.tr("pgp-paste-text", App.revision)
            Layout.fillWidth: true
        }
        ScrollView {
            Layout.fillWidth: true
            Layout.preferredHeight: Theme.px(160)
            TextArea {
                id: pasteField
                wrapMode: TextEdit.WrapAnywhere
                selectByMouse: true
                font.family: "monospace"
                color: Theme.text
                background: Rectangle { color: Theme.card; border.color: Theme.outline; radius: Theme.radiusM }
                Accessible.name: App.tr("pgp-paste-title", App.revision)
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            AppButton {
                text: App.tr("dialog-cancel", App.revision)
                onClicked: pasteDialog.close()
            }
            AppButton {
                kind: "primary"
                text: App.tr("pgp-import", App.revision)
                enabled: pasteField.text.trim() !== ""
                onClicked: {
                    Pgp.importText(pasteField.text, "public")
                    pasteDialog.close()
                }
            }
        }
    }

    MlsSettings {
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("pgp-experimental", App.revision)
        color: Theme.warn
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    Txt {
        text: App.tr("pgp-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("pgp-limits", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    SwitchRow {
        Layout.fillWidth: true
        enabled: !root.locked
        label: App.tr("pgp-enable", App.revision)
        hint: App.tr("pgp-enable-hint", App.revision)
        value: root.on
        onToggledTo: on => Pgp.switchOn(on)
    }
    Txt {
        visible: root.view.status === "memory"
        text: App.tr("pgp-status-memory", App.revision)
        color: Theme.warn
        Layout.fillWidth: true
    }
    Txt {
        objectName: "pgpStatusLost"
        visible: ["unreadable", "rolled-back", "missing", "blocked"].indexOf(root.view.status) >= 0
        text: App.tr("pgp-status-" + root.view.status, App.revision)
        color: Theme.warn
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    // The stored list is gone, did not open, or the keyring does not answer: nothing is written
    // or encrypted until the person chooses this.
    AppButton {
        id: startEmptyButton
        objectName: "startEmptyButton"
        visible: ["unreadable", "rolled-back", "missing", "blocked"].indexOf(root.view.status) >= 0
                 && !root.locked
        text: App.tr("pgp-start-empty", App.revision)
        onClicked: startEmptyDialog.open()
    }
    // Names what is lost; a copy of the file put back comes first (EN-18).
    ConfirmDialog {
        id: startEmptyDialog
        objectName: "startEmptyDialog"
        title: App.tr("pgp-start-empty-title", App.revision)
        message: App.tr(root.view.status === "blocked" ? "pgp-start-empty-text-blocked" : "pgp-start-empty-text", App.revision)
        confirmText: App.tr("pgp-start-empty", App.revision)
        danger: true
        onConfirmed: Pgp.startEmptyList()
    }
    // The key list was wiped from memory (panic lock): only reading it again brings it back.
    ColumnLayout {
        visible: root.locked
        Layout.fillWidth: true
        spacing: Theme.s2
        Txt {
            text: App.tr("pgp-locked", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
        }
        AppButton {
            text: App.tr("pgp-unlock-keys", App.revision)
            onClicked: Pgp.unlockKeys()
        }
    }
    Rectangle {
        visible: root.notice !== null
        Layout.fillWidth: true
        implicitHeight: noticeRow.implicitHeight + 2 * Theme.s2
        radius: Theme.radiusM
        color: Theme.card
        border.color: Theme.line
        RowLayout {
            id: noticeRow
            anchors.fill: parent
            anchors.margins: Theme.s2
            Txt {
                text: root.notice ? root.noticeText(root.notice) : ""
                Layout.fillWidth: true
                Accessible.role: Accessible.AlertMessage
            }
            AppButton {
                text: App.tr("dialog-close", App.revision)
                onClicked: Pgp.dismissNotice()
            }
        }
    }

    ColumnLayout {
        visible: root.on && !root.locked
        Layout.fillWidth: true
        spacing: Theme.s4

        // A key change waits: the person has to look at it.
        Repeater {
            model: root.pending
            delegate: Rectangle {
                required property var modelData
                Layout.fillWidth: true
                implicitHeight: pendingRow.implicitHeight + 2 * Theme.s3
                radius: Theme.radiusM
                color: Theme.warnBg
                border.color: Theme.warn
                RowLayout {
                    id: pendingRow
                    anchors.fill: parent
                    anchors.margins: Theme.s3
                    Txt {
                        text: App.trArgs("pgp-change-text", JSON.stringify({ email: modelData.email }), App.revision)
                        color: Theme.warn
                        font.bold: true
                        Layout.fillWidth: true
                    }
                    AppButton {
                        text: App.tr("pgp-change-review", App.revision)
                        onClicked: {
                            changeDialog.change = modelData
                            changeDialog.open()
                        }
                    }
                }
            }
        }

        // ---- own keys ----
        Txt {
            text: App.tr("pgp-own-title", App.revision)
            font.bold: true
            font.pixelSize: Theme.fontLarge
            Layout.fillWidth: true
            Accessible.role: Accessible.Heading
        }
        Txt {
            text: App.tr("pgp-own-hint", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Repeater {
            model: root.view.own || []
            delegate: PgpKeyCard {
                required property var modelData
                key: modelData
                own: true
                current: modelData.fingerprint === root.config.ownKey
                onUseRequested: Pgp.setOwnKey(modelData.fingerprint)
                onRemoveRequested: {
                    removeDialog.fingerprint = modelData.fingerprint
                    removeDialog.own = true
                    removeDialog.open()
                }
            }
        }
        Flow {
            Layout.fillWidth: true
            spacing: Theme.s2
            AppButton {
                text: App.tr("pgp-import-secret", App.revision)
                onClicked: root.chooseFile("secret")
            }
            AppButton {
                text: App.tr("pgp-import-agent", App.revision)
                onClicked: root.chooseFile("agent")
            }
        }
        Txt {
            text: App.tr("pgp-import-agent-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        SwitchRow {
            Layout.fillWidth: true
            label: App.tr("pgp-sign-default", App.revision)
            hint: App.tr("pgp-sign-default-hint", App.revision)
            value: root.config.sign === true
            onToggledTo: on => Pgp.setSignDefault(on)
        }
        SwitchRow {
            Layout.fillWidth: true
            label: App.tr("pgp-loopback", App.revision)
            hint: App.tr("pgp-loopback-hint", App.revision)
            value: root.config.agentLoopback === true
            onToggledTo: on => Pgp.setAgentLoopback(on)
        }

        // ---- contacts ----
        Txt {
            text: App.tr("pgp-contacts-title", App.revision)
            font.bold: true
            font.pixelSize: Theme.fontLarge
            Layout.fillWidth: true
            Accessible.role: Accessible.Heading
        }
        Txt {
            visible: (root.view.contacts || []).length === 0
            text: App.tr("pgp-contacts-empty", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Repeater {
            model: root.view.contacts || []
            delegate: PgpKeyCard {
                required property var modelData
                key: modelData
                onVerifiedToggled: on => Pgp.setTrust(modelData.fingerprint, on)
                onRemoveRequested: {
                    removeDialog.fingerprint = modelData.fingerprint
                    removeDialog.own = false
                    removeDialog.open()
                }
            }
        }
        Flow {
            Layout.fillWidth: true
            spacing: Theme.s2
            AppButton {
                text: App.tr("pgp-import-public", App.revision)
                onClicked: root.chooseFile("public")
            }
            AppButton {
                text: App.tr("pgp-import-paste", App.revision)
                onClicked: pasteDialog.open()
            }
        }

        // ---- lookups, only when asked ----
        Txt {
            text: App.tr("pgp-lookup-title", App.revision)
            font.bold: true
            font.pixelSize: Theme.fontLarge
            Layout.fillWidth: true
            Accessible.role: Accessible.Heading
        }
        Txt {
            text: App.tr("pgp-lookup-hint", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        InputField {
            id: lookupField
            placeholderText: App.tr("pgp-lookup-placeholder", App.revision)
            Accessible.name: App.tr("pgp-lookup-placeholder", App.revision)
            Layout.fillWidth: true
        }
        Flow {
            Layout.fillWidth: true
            spacing: Theme.s2
            AppButton {
                text: App.tr("pgp-lookup-wkd", App.revision)
                enabled: root.config.wkdEnabled === true && lookupField.text.trim() !== "" && view.busy !== true
                onClicked: Pgp.fetchWkd(lookupField.text)
            }
            AppButton {
                text: App.tr("pgp-lookup-server", App.revision)
                enabled: root.config.keyserverEnabled === true && lookupField.text.trim() !== "" && view.busy !== true
                onClicked: Pgp.fetchKeyserver(lookupField.text)
            }
        }
        SwitchRow {
            Layout.fillWidth: true
            label: App.tr("pgp-wkd-enable", App.revision)
            hint: App.tr("pgp-wkd-hint", App.revision)
            value: root.config.wkdEnabled === true
            onToggledTo: on => Pgp.setWkd(on)
        }
        SwitchRow {
            Layout.fillWidth: true
            label: App.tr("pgp-server-enable", App.revision)
            hint: App.tr("pgp-server-hint", App.revision)
            value: root.config.keyserverEnabled === true
            onToggledTo: on => Pgp.setKeyserver(on, serverUrl.text, root.config.keyserverKind || "vks")
        }
        InputField {
            id: serverUrl
            text: root.config.keyserverUrl || ""
            placeholderText: App.tr("pgp-server-url", App.revision)
            Accessible.name: App.tr("pgp-server-url", App.revision)
            Layout.fillWidth: true
            onEditingFinished: Pgp.setKeyserver(root.config.keyserverEnabled === true, text, root.config.keyserverKind || "vks")
        }
        ChoiceRow {
            Layout.fillWidth: true
            title: App.tr("pgp-server-kind", App.revision)
            current: root.config.keyserverKind || "vks"
            choices: [{ value: "vks", label: App.tr("pgp-server-kind-vks", App.revision) }, { value: "hkp", label: App.tr("pgp-server-kind-hkp", App.revision) }]
            onPicked: v => Pgp.setKeyserver(root.config.keyserverEnabled === true, serverUrl.text, v)
        }

        // ---- key management ----
        AppButton {
            objectName: "manageKeys"
            text: App.tr("keys-open", App.revision)
            onClicked: root.keysRequested()
        }
        // ---- the lock ----
        AppButton {
            text: App.tr("pgp-lock-now", App.revision)
            onClicked: Pgp.lockKeys()
        }
        Txt {
            text: App.tr("pgp-lock-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
    }
}
