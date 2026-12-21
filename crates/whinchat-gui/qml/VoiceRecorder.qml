import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Recording a voice message: the consent text, then the bar that shows the microphone is open
// (red dot, time, level, a way to cancel and to send). The microphone opens only in `start()`,
// which the record button calls after the person agreed in the dialog, and closes when the
// recording is sent or cancelled, the conversation changes or the screen locks. The
// recording never goes to disk: it is encoded in the decoder process and sent as a file.
Item {
    id: root
    property string accountId
    property string convId
    // Sending is possible right now (connected, not editing).
    property bool usable: true
    // The person agreed to the microphone text in this run; asked again after a restart.
    property bool consented: false
    // This bar's conversation holds the recording (there is one microphone for all panes).
    readonly property bool mine: Media.recording && owner === accountId + "|" + convId
    property string owner: ""
    readonly property bool busyElsewhere: Media.recording && !mine
    readonly property string errorText: !Media.recording && Media.recordError !== "" && tried ? App.tr(Media.recordError, App.revision) : ""
    property bool tried: false
    readonly property alias dialog: consent
    readonly property int maxSeconds: Media.maxRecordSeconds()

    implicitHeight: mine || errorText !== "" ? bar.implicitHeight + Theme.s2 : 0
    height: implicitHeight
    visible: height > 0

    function mmss(ms) {
        const s = Math.floor(ms / 1000)
        return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0")
    }
    // The record button was clicked.
    function ask() {
        if (!usable || Media.recording)
            return
        if (consented)
            start()
        else
            consent.open()
    }
    function start() {
        tried = true
        owner = accountId + "|" + convId
        Media.recordStart(accountId)
    }
    function send() {
        Media.recordSend(accountId, convId)
        owner = ""
    }
    function cancel() {
        Media.recordCancel()
        owner = ""
    }
    // The microphone belongs to the conversation it was opened for.
    onConvIdChanged: if (Media.recording && owner !== "") cancel()
    onAccountIdChanged: if (Media.recording && owner !== "") cancel()
    Component.onDestruction: if (Media.recording && owner !== "") Media.recordCancel()
    // Nobody sees the red bar of a window that is hidden (to the tray) or covered by the lock
    // screen: the microphone closes then, whatever the way the window went away.
    function dropIfOpen() {
        if (Media.recording && owner !== "")
            cancel()
    }
    Connections {
        target: root.Window.window
        function onVisibleChanged() {
            if (!root.Window.window.visible)
                root.dropIfOpen()
        }
    }
    Connections {
        target: Privacy
        function onLockedChanged() {
            if (Privacy.locked)
                root.dropIfOpen()
        }
    }

    Timer {
        interval: 100
        repeat: true
        running: root.mine
        onTriggered: Media.poll()
    }

    Rectangle {
        anchors.fill: parent
        color: Theme.panel
    }
    RowLayout {
        id: bar
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.leftMargin: Theme.s3
        anchors.rightMargin: Theme.s2
        anchors.verticalCenter: parent.verticalCenter
        spacing: Theme.s2
        Icon {
            visible: root.mine
            name: "circle-fill"
            color: Theme.danger
            size: Theme.px(14)
            SequentialAnimation on opacity {
                running: root.mine && !App.motionReduced
                loops: Animation.Infinite
                NumberAnimation { to: 0.3; duration: 600 }
                NumberAnimation { to: 1; duration: 600 }
            }
        }
        Txt {
            objectName: "recordTime"
            visible: root.mine
            text: App.trArgs("record-time", JSON.stringify({ time: root.mmss(Media.recordMs), max: root.mmss(root.maxSeconds * 1000) }), App.revision)
            font.bold: true
            wrapMode: Text.NoWrap
            Accessible.role: Accessible.StaticText
            Accessible.name: App.tr("record-active", App.revision) + ", " + text
        }
        Rectangle {
            visible: root.mine
            Layout.preferredWidth: Theme.px(80)
            Layout.preferredHeight: Theme.px(6)
            radius: height / 2
            color: Theme.line
            Accessible.ignored: true
            Rectangle {
                width: parent.width * Math.max(0, Math.min(1, Media.recordLevel))
                height: parent.height
                radius: parent.radius
                color: Theme.accent
            }
        }
        Txt {
            objectName: "recordNote"
            text: root.mine ? (Media.recordLimit ? App.tr("record-limit", App.revision) : App.tr("record-note", App.revision)) : root.errorText
            color: root.mine && !Media.recordLimit ? Theme.muted : Theme.danger
            font.pixelSize: Theme.fontSmall
            elide: Text.ElideRight
            wrapMode: Text.NoWrap
            Layout.fillWidth: true
            Accessible.role: Accessible.StaticText
            Accessible.name: text
        }
        AppButton {
            objectName: "recordCancel"
            visible: root.mine
            text: App.tr("record-cancel", App.revision)
            onClicked: root.cancel()
        }
        AppButton {
            objectName: "recordSend"
            visible: root.mine
            kind: "primary"
            glyph: "paper-plane-right"
            text: App.tr("record-send", App.revision)
            enabled: root.usable && Media.recordMs >= 500
            onClicked: root.send()
        }
        IconButton {
            visible: !root.mine && root.errorText !== ""
            glyph: "x"
            tip: App.tr("dialog-close", App.revision)
            onClicked: root.tried = false
        }
    }

    // The consent text: what is recorded, where it goes, how long.
    AppDialog {
        id: consent
        objectName: "recordConsent"
        title: App.tr("record-consent-title", App.revision)
        preferredWidth: Theme.px(460)
        Txt {
            text: App.trArgs("record-consent-body", JSON.stringify({ minutes: Math.floor(root.maxSeconds / 60) }), App.revision)
            Layout.fillWidth: true
        }
        RowLayout {
            Layout.fillWidth: true
            Layout.topMargin: Theme.s2
            spacing: Theme.s2
            Item { Layout.fillWidth: true }
            AppButton {
                objectName: "recordConsentNo"
                text: App.tr("dialog-cancel", App.revision)
                onClicked: consent.close()
            }
            AppButton {
                objectName: "recordConsentYes"
                kind: "primary"
                glyph: "microphone"
                text: App.tr("record-consent-yes", App.revision)
                onClicked: {
                    consent.close()
                    root.consented = true
                    root.start()
                }
            }
        }
    }
}
