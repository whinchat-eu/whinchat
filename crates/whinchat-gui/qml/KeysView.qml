import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Dialogs
import QtQuick.Layouts
import eu.whinchat.app
import "PgpUtil.js" as PgpUtil

// Keys and trust (docs/keys-and-trust.md): your OpenPGP keys, the keys of your contacts with the
// level you gave each one (unknown, seen, verified, blocked), the comparison of fingerprints, and,
// in a section of its own, the verification of your Matrix devices. The levels are kept on this
// computer only. The Matrix verification belongs to the Matrix account and is not mixed in.
AppDialog {
    id: root
    readonly property var view: PgpUtil.parse(Pgp.viewJson)
    readonly property var own: view.own || []
    readonly property var contacts: view.contacts || []
    readonly property var pending: view.pending || []
    readonly property var notice: view.notice || null
    readonly property bool on: view.enabled === true
    readonly property bool locked: view.locked === true
    property string verifyFp: ""
    // The Matrix accounts that can verify devices (the capability of the backend).
    property var matrixAccounts: []
    signal verifyDeviceRequested(string accountId)
    readonly property alias form: form
    readonly property alias verifyDialog: verifyDialog

    title: App.tr("keys-title", App.revision)
    preferredWidth: Theme.px(760)

    function keyByFp(fp) {
        for (const k of own)
            if (k.fingerprint === fp)
                return k
        for (const k of contacts)
            if (k.fingerprint === fp)
                return k
        return ({})
    }
    // The comparison dialog of a key (the first contact when none is named).
    function showVerify(fp) {
        verifyFp = fp || (contacts.length > 0 ? contacts[0].fingerprint : own.length > 0 ? own[0].fingerprint : "")
        if (verifyFp !== "")
            verifyDialog.open()
    }
    function date(ms) {
        return ms === null || ms === undefined ? "" : new Date(ms).toISOString().slice(0, 10)
    }
    function noticeText(n) {
        return App.trArgs("pgp-notice-" + n.kind, JSON.stringify({ count: n.count || 0, email: n.detail || "" }), App.revision)
    }
    function refreshMatrix() {
        const list = []
        for (let i = 0; i < probe.count; i++) {
            const row = probe.itemAt(i)
            if (row && row.capVerification === true)
                list.push({ accountId: row.accountId, label: row.label || row.accountId })
        }
        matrixAccounts = list
    }
    onAboutToShow: {
        refreshMatrix()
        Pgp.dismissNotice()
    }
    onClosed: Pgp.dismissNotice()
    onPendingChanged: if (visible && pending.length > 0 && notice && notice.kind === "key-change") {
        changeDialog.change = pending[0]
        changeDialog.open()
    }

    Component {
        id: fileDialog
        FileDialog {
            property string kind: "public"
            property string target: "import"
            title: App.tr("pgp-choose-file", App.revision)
            onAccepted: {
                const path = PgpUtil.localPath(selectedFile)
                if (target === "export")
                    Pgp.exportPublicFile(kind, path)
                else
                    Pgp.importFile(path, kind)
                destroy()
            }
            onRejected: destroy()
        }
    }
    function importFile(kind) {
        fileDialog.createObject(root, { kind: kind, target: "import", fileMode: FileDialog.OpenFile }).open()
    }
    function exportKey(fp) {
        fileDialog.createObject(root, { kind: fp, target: "export", fileMode: FileDialog.SaveFile }).open()
    }

    KeyFormDialog {
        id: form
    }
    KeyVerifyDialog {
        id: verifyDialog
        key: root.keyByFp(root.verifyFp)
    }
    PgpKeyChangeDialog {
        id: changeDialog
    }
    ConfirmDialog {
        id: removeDialog
        property string fingerprint
        property bool ownKey: false
        title: App.tr("pgp-remove-title", App.revision)
        message: App.tr(ownKey ? "pgp-remove-own-text" : "pgp-remove-text", App.revision)
        confirmText: App.tr("pgp-key-remove", App.revision)
        danger: true
        onConfirmed: ownKey ? Pgp.removeOwn(fingerprint) : Pgp.removeContact(fingerprint)
    }

    Txt {
        text: App.tr("keys-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        visible: !root.on
        text: App.tr("keys-off", App.revision)
        color: Theme.warn
        font.bold: true
        Layout.fillWidth: true
    }
    Txt {
        visible: root.locked
        text: App.tr("keys-locked", App.revision)
        color: Theme.warn
        font.bold: true
        Layout.fillWidth: true
    }
    // A key change: nothing is encrypted to that address until it is decided.
    Rectangle {
        objectName: "changeBanner"
        visible: root.pending.length > 0
        Layout.fillWidth: true
        implicitHeight: bannerRow.implicitHeight + 2 * Theme.s3
        radius: Theme.radiusM
        color: Theme.card
        border.color: Theme.warn
        RowLayout {
            id: bannerRow
            anchors.fill: parent
            anchors.margins: Theme.s3
            spacing: Theme.s3
            Txt {
                text: App.trArgs("keys-change-banner", JSON.stringify({ count: root.pending.length }), App.revision)
                color: Theme.warn
                font.bold: true
                Layout.fillWidth: true
                Accessible.role: Accessible.AlertMessage
            }
            AppButton {
                text: App.tr("keys-change-decide", App.revision)
                onClicked: {
                    changeDialog.change = root.pending[0]
                    changeDialog.open()
                }
            }
        }
    }
    RowLayout {
        visible: root.notice !== null && root.notice.kind !== "key-change"
        Layout.fillWidth: true
        Txt {
            objectName: "keysNotice"
            text: root.notice ? root.noticeText(root.notice) : ""
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
            Accessible.name: text
        }
        AppButton {
            text: App.tr("dialog-close", App.revision)
            onClicked: Pgp.dismissNotice()
        }
    }

    // ---- own keys ----
    Txt {
        text: App.tr("keys-own-title", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Txt {
        visible: root.own.length === 0
        text: App.tr("keys-own-empty", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Repeater {
        model: root.own
        delegate: KeyTrustCard {
            required property var modelData
            key: modelData
            own: true
            current: modelData.fingerprint === (root.view.config || {}).ownKey
            onVerifyRequested: {
                root.verifyFp = modelData.fingerprint
                verifyDialog.open()
            }
            onExportRequested: root.exportKey(modelData.fingerprint)
            onCopyRequested: clip.copyText(Pgp.publicKeyText(modelData.fingerprint))
            onFormRequested: mode => form.ask(mode, modelData.fingerprint)
            onUseRequested: Pgp.setOwnKey(modelData.fingerprint)
            onRemoveRequested: {
                removeDialog.fingerprint = modelData.fingerprint
                removeDialog.ownKey = true
                removeDialog.open()
            }
        }
    }
    Flow {
        Layout.fillWidth: true
        spacing: Theme.s2
        AppButton {
            objectName: "newKey"
            kind: "primary"
            enabled: root.on && !root.locked
            text: App.tr("keys-new", App.revision)
            onClicked: form.ask("generate", "")
        }
        AppButton {
            enabled: root.on && !root.locked
            text: App.tr("pgp-import-secret", App.revision)
            onClicked: root.importFile("secret")
        }
        AppButton {
            enabled: root.on && !root.locked
            text: App.tr("keys-restore", App.revision)
            onClicked: form.ask("restore", "")
        }
    }

    // ---- contacts' keys ----
    Txt {
        text: App.tr("keys-contacts-title", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("keys-levels-hint", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        visible: root.contacts.length === 0
        text: App.tr("pgp-contacts-empty", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Repeater {
        model: root.contacts
        delegate: KeyTrustCard {
            required property var modelData
            key: modelData
            onLevelPicked: level => Pgp.setTrustLevel(modelData.fingerprint, level)
            onVerifyRequested: {
                root.verifyFp = modelData.fingerprint
                verifyDialog.open()
            }
            onExportRequested: root.exportKey(modelData.fingerprint)
            onCopyRequested: clip.copyText(Pgp.publicKeyText(modelData.fingerprint))
            onRemoveRequested: {
                removeDialog.fingerprint = modelData.fingerprint
                removeDialog.ownKey = false
                removeDialog.open()
            }
        }
    }
    Flow {
        Layout.fillWidth: true
        spacing: Theme.s2
        AppButton {
            enabled: root.on && !root.locked
            text: App.tr("pgp-import-public", App.revision)
            onClicked: root.importFile("public")
        }
        AppButton {
            enabled: root.on && !root.locked
            text: App.tr("pgp-import-paste", App.revision)
            onClicked: form.ask("paste", "")
        }
        AppButton {
            enabled: root.on && !root.locked
            text: App.tr("keys-revocation", App.revision)
            onClicked: form.ask("revocation", "")
        }
    }
    Txt {
        text: App.tr("keys-lookup-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }

    // ---- MLS identities: one per one-to-one chat with a session (docs/mls.md) ----
    MlsIdentities {
        Layout.fillWidth: true
    }

    // ---- Matrix devices: their own state, kept by the Matrix account ----
    Txt {
        text: App.tr("keys-matrix-title", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("keys-matrix-hint", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        objectName: "noMatrix"
        visible: root.matrixAccounts.length === 0
        text: App.tr("keys-matrix-none", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Repeater {
        model: root.matrixAccounts
        delegate: RowLayout {
            required property var modelData
            readonly property var verifyView: PgpUtil.parse(App.verifyJson)
            readonly property bool waiting: verifyView.state === "requested" && verifyView.account === modelData.accountId
            Layout.fillWidth: true
            spacing: Theme.s3
            Txt {
                text: modelData.label + (waiting ? " · " + App.tr("account-verify-pending", App.revision) : "")
                font.bold: true
                color: waiting ? Theme.warn : Theme.text
                elide: Text.ElideRight
                wrapMode: Text.NoWrap
                Layout.fillWidth: true
            }
            AppButton {
                text: App.tr("account-verify", App.revision)
                Accessible.name: App.tr("account-verify", App.revision) + " " + modelData.label
                onClicked: root.verifyDeviceRequested(modelData.accountId)
            }
        }
    }

    // The accounts, read through a hidden repeater (the model has no JavaScript access to its rows).
    Repeater {
        id: probe
        model: AccountsModel
        onCountChanged: root.refreshMatrix()
        delegate: Item {
            required property string accountId
            required property string label
            required property bool capVerification
            visible: false
            width: 0
            height: 0
        }
    }
    // The clipboard, through a hidden text edit (what the copy button does).
    TextEdit {
        id: clip
        visible: false
        function copyText(t) {
            text = t
            selectAll()
            copy()
            text = ""
        }
    }
}
