import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The screen of the panic lock: it covers the whole window, above every dialog, and shows no
// message, name or number. With a passphrase set it asks for it; without one a click unlocks (the
// keys left the memory all the same, and come back from the system keyring).
Popup {
    id: root
    readonly property var view: Util.parseObject(Privacy.viewJson) || ({})
    readonly property bool needsPassphrase: view.hasPassphrase === true
    readonly property int waitSeconds: Math.ceil((view.retryInMs || 0) / 1000)
    readonly property string problem: view.unlockError || ""

    parent: Overlay.overlay
    x: 0
    y: 0
    width: parent ? parent.width : 400
    height: parent ? parent.height : 300
    z: 10000
    padding: 0
    modal: true
    focus: true
    closePolicy: Popup.NoAutoClose
    Overlay.modal: Rectangle { color: Theme.canvas }
    background: Rectangle { color: Theme.canvas }

    function sync() {
        if (Privacy.locked)
            open()
        else
            close()
    }
    function submit() {
        Privacy.unlock(pass.text)
        pass.clear()
    }
    Component.onCompleted: sync()
    onOpened: {
        pass.clear()
        if (needsPassphrase)
            pass.forceActiveFocus()
        else
            unlockButton.forceActiveFocus()
    }
    onClosed: pass.clear()
    Connections {
        target: Privacy
        function onLockedChanged() { root.sync() }
    }
    // Counts the wait down.
    Timer {
        interval: 1000
        repeat: true
        running: root.opened && root.waitSeconds > 0
        onTriggered: Privacy.refresh()
    }

    contentItem: Item {
        ColumnLayout {
            anchors.centerIn: parent
            width: Math.min(parent.width - 2 * Theme.s5, Theme.px(420))
            spacing: Theme.s3
            Icon {
                name: "shield"
                size: Theme.px(48)
                color: Theme.accent
                Layout.alignment: Qt.AlignHCenter
            }
            Txt {
                text: App.tr("lock-title", App.revision)
                font.bold: true
                font.pixelSize: Theme.fontLarge
                horizontalAlignment: Text.AlignHCenter
                Layout.fillWidth: true
                Accessible.role: Accessible.Heading
            }
            Txt {
                text: App.tr(root.needsPassphrase ? "lock-ask-passphrase" : "lock-no-passphrase", App.revision)
                color: Theme.muted
                horizontalAlignment: Text.AlignHCenter
                Layout.fillWidth: true
            }
            InputField {
                id: pass
                visible: root.needsPassphrase
                echoMode: TextInput.Password
                placeholderText: App.tr("lock-passphrase", App.revision)
                Accessible.name: App.tr("lock-passphrase", App.revision)
                enabled: root.waitSeconds === 0
                Layout.fillWidth: true
                onAccepted: root.submit()
            }
            Txt {
                visible: root.problem !== ""
                text: root.problem === "wait" || root.waitSeconds > 0
                    ? App.trArgs("lock-wait", JSON.stringify({ n: Math.max(1, root.waitSeconds) }), App.revision)
                    : App.tr("lock-wrong", App.revision)
                color: Theme.danger
                horizontalAlignment: Text.AlignHCenter
                Layout.fillWidth: true
                Accessible.role: Accessible.AlertMessage
            }
            AppButton {
                id: unlockButton
                kind: "primary"
                text: App.tr("lock-unlock", App.revision)
                enabled: root.waitSeconds === 0
                Layout.alignment: Qt.AlignHCenter
                onClicked: root.submit()
            }
        }
    }
}
