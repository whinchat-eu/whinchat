import QtQuick
import QtQuick.Layouts
import eu.whinchat.app
import "PanicKeys.js" as PanicKeys

// The panic lock: lock now, the shortcut, the passphrase of the lock screen and what locking
// does besides hiding the window. The text says plainly what this protects and what it does not.
ColumnLayout {
    id: root
    readonly property var view: Util.parseObject(Privacy.viewJson) || ({})
    readonly property string result: view.passphraseResult || ""
    property bool capturing: false
    // The combination that was refused last (it belongs to a shortcut of the app).
    property string refused: ""
    // The refused combination is the push-to-talk key of the calls, not one the app uses.
    property bool refusedPtt: false

    spacing: Theme.s3
    function closePopups() {
        wipeAsk.close()
        wipeDraftsAsk.close()
    }

    ConfirmDialog {
        id: wipeAsk
        title: App.tr("lock-wipe-title", App.revision)
        message: App.tr("lock-wipe-text", App.revision)
        confirmText: App.tr("lock-wipe-confirm", App.revision)
        danger: true
        onConfirmed: Privacy.setFlag("wipeCacheOnLock", true)
    }
    ConfirmDialog {
        id: wipeDraftsAsk
        objectName: "wipeDraftsAsk"
        title: App.tr("lock-wipe-drafts-title", App.revision)
        message: App.tr("lock-wipe-drafts-text", App.revision)
        confirmText: App.tr("lock-wipe-confirm", App.revision)
        danger: true
        onConfirmed: Privacy.setFlag("wipeDraftsOnLock", true)
    }

    Txt {
        text: App.tr("lock-heading", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("lock-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("lock-limits", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    AppButton {
        text: App.tr("lock-now", App.revision)
        glyph: "shield"
        onClicked: Privacy.panicLock()
    }

    // ---- the shortcut ----
    Txt {
        text: App.tr("lock-shortcut", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    RowLayout {
        spacing: Theme.s3
        Layout.fillWidth: true
        Txt {
            text: root.capturing ? App.tr("lock-shortcut-press", App.revision) : (root.view.panicShortcut || "")
            font.family: "monospace"
            Layout.fillWidth: true
            Accessible.name: App.tr("lock-shortcut", App.revision) + ": " + text
        }
        AppButton {
            id: change
            text: root.capturing ? App.tr("dialog-cancel", App.revision) : App.tr("lock-shortcut-change", App.revision)
            onClicked: {
                root.capturing = !root.capturing
                root.refused = ""
                if (root.capturing)
                    capture.forceActiveFocus()
            }
        }
    }
    // Takes the next key combination; Esc leaves.
    Item {
        id: capture
        width: 1
        height: 1
        focus: root.capturing
        Keys.onPressed: event => {
            event.accepted = true
            if (event.key === Qt.Key_Escape) {
                root.capturing = false
                return
            }
            const m = event.modifiers
            const s = PanicKeys.sequenceOf(event.key, (m & Qt.ControlModifier) !== 0,
                (m & Qt.AltModifier) !== 0, (m & Qt.ShiftModifier) !== 0, (m & Qt.MetaModifier) !== 0)
            if (PanicKeys.isReserved(s)) {
                root.refused = s
                root.refusedPtt = false
                return
            }
            // The key that is held to talk in a call (settings, Calls) would lock instead.
            if (s !== "" && CallDevices.pushToTalk && s === CallDevices.pttKey) {
                root.refused = s
                root.refusedPtt = true
                return
            }
            if (s !== "") {
                root.refused = ""
                Privacy.setShortcut(s)
                root.capturing = false
                change.forceActiveFocus()
            }
        }
    }
    // A stored combination that the app uses itself: said every time, never changed on its own.
    Txt {
        objectName: "shortcutConflict"
        visible: PanicKeys.isReserved(root.view.panicShortcut || "")
        text: App.trArgs("lock-shortcut-conflict", JSON.stringify({ keys: root.view.panicShortcut || "" }), App.revision)
        color: Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    Txt {
        objectName: "shortcutRefused"
        visible: root.refused !== ""
        text: App.trArgs(root.refusedPtt ? "lock-shortcut-ptt" : "lock-shortcut-reserved", JSON.stringify({ keys: root.refused }), App.revision)
        color: Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    Txt {
        text: App.tr("lock-shortcut-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }

    // ---- the passphrase ----
    Txt {
        text: App.tr("lock-pass-heading", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr(root.view.hasPassphrase ? "lock-pass-is-set" : "lock-pass-is-none", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    InputField {
        id: current
        visible: root.view.hasPassphrase === true
        echoMode: TextInput.Password
        placeholderText: App.tr("lock-pass-current", App.revision)
        Accessible.name: App.tr("lock-pass-current", App.revision)
        Layout.fillWidth: true
    }
    InputField {
        id: fresh
        echoMode: TextInput.Password
        placeholderText: App.tr("lock-pass-new", App.revision)
        Accessible.name: App.tr("lock-pass-new", App.revision)
        Layout.fillWidth: true
    }
    RowLayout {
        spacing: Theme.s2
        AppButton {
            text: App.tr(root.view.hasPassphrase ? "lock-pass-change" : "lock-pass-set", App.revision)
            enabled: fresh.text.length > 0
            onClicked: {
                Privacy.setPassphrase(current.text, fresh.text)
                current.clear()
                fresh.clear()
            }
        }
        AppButton {
            visible: root.view.hasPassphrase === true
            text: App.tr("lock-pass-remove", App.revision)
            onClicked: {
                Privacy.setPassphrase(current.text, "")
                current.clear()
                fresh.clear()
            }
        }
    }
    Txt {
        visible: root.result !== ""
        text: App.tr("lock-pass-result-" + root.result, App.revision)
        color: root.result === "set" || root.result === "removed" ? Theme.muted : Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }

    // ---- what locking does besides ----
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("lock-wipe-cache", App.revision)
        hint: App.tr("lock-wipe-cache-hint", App.revision)
        value: root.view.wipeCacheOnLock === true
        onToggledTo: on => {
            if (on)
                wipeAsk.open()
            else
                Privacy.setFlag("wipeCacheOnLock", false)
        }
    }
    SwitchRow {
        objectName: "wipeDraftsRow"
        Layout.fillWidth: true
        label: App.tr("lock-wipe-drafts", App.revision)
        hint: App.tr("lock-wipe-drafts-hint", App.revision)
        value: root.view.wipeDraftsOnLock === true
        onToggledTo: on => {
            if (on)
                wipeDraftsAsk.open()
            else
                Privacy.setFlag("wipeDraftsOnLock", false)
        }
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("lock-rotate", App.revision)
        hint: App.tr(root.view.keyRotationAvailable === true ? "lock-rotate-hint" : "lock-rotate-unavailable", App.revision)
        value: root.view.rotateOnUnlock === true
        onToggledTo: on => Privacy.setFlag("rotateOnUnlock", on)
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("lock-disconnect", App.revision)
        hint: App.tr("lock-disconnect-hint", App.revision)
        value: root.view.disconnectOnLock === true
        onToggledTo: on => Privacy.setFlag("disconnectOnLock", on)
    }
}
