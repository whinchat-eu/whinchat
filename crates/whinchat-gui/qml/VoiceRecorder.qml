import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Recording a voice message: the consent text, then the bar that shows the microphone is open
// (red dot, time, level, a way to cancel and to send). The microphone opens only in `start()`,
// which the record button calls after the person agreed in the dialog, or in `resume()` (a click).
// It closes when the recording is sent or cancelled, and it pauses (closed, what was recorded is
// kept) when the window is minimised or hidden, the pane shows another conversation or the screen
// locks: a recording is never dropped without the person's click. A paused recording shows in
// its conversation, and the other panes say that one waits. The recording never goes to disk: it
// is encoded in the decoder process and sent as a file.
Item {
    id: root
    property string accountId
    property string convId
    // Sending is possible right now (connected, not editing).
    property bool usable: true
    // The person agreed to the microphone text in this run; asked again after a restart.
    property bool consented: false
    // This bar's conversation holds the recording (there is one microphone for all panes; the
    // owner is kept by `Media`, so it outlives the pane that started it).
    readonly property bool mine: Media.recording && Media.recordOwner === accountId + "|" + convId
    readonly property bool busyElsewhere: Media.recording && !mine
    readonly property bool paused: mine && Media.recordPaused
    // A paused recording of another conversation: said here, so it is not forgotten.
    readonly property bool waitsElsewhere: busyElsewhere && Media.recordPaused
    readonly property string errorText: (!Media.recording || paused) && Media.recordError !== "" && tried ? App.tr(Media.recordError, App.revision) : ""
    property bool tried: false
    // A narrow window (a phone-sized 360 px): the buttons show their icons only (names and tips
    // stay), and the note gives way to them; the time says "paused" to a screen reader.
    readonly property bool narrow: width < Theme.px(560)
    readonly property alias dialog: consent
    readonly property int maxSeconds: Media.maxRecordSeconds()

    implicitHeight: mine || waitsElsewhere || errorText !== "" ? bar.implicitHeight + Theme.s2 : 0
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
        Media.recordOwner = accountId + "|" + convId
        Media.recordStart(accountId)
    }
    function send() {
        Media.recordSend(accountId, convId)
    }
    function cancel() {
        Media.recordCancel()
    }
    function resume() {
        tried = true
        Media.recordResume()
    }
    // The microphone belongs to the conversation it was opened for: shown no longer (another
    // conversation, the pane closed), the recording pauses and waits there.
    onMineChanged: if (!mine && Media.recording) Media.recordPause()
    Component.onDestruction: if (mine) Media.recordPause()
    // Nobody sees the red bar of a window that is minimised, hidden (to the tray) or covered by
    // the lock screen: the microphone closes then, whatever the way the window went away.
    function pauseIfOpen() {
        if (mine)
            Media.recordPause()
    }
    Connections {
        target: root.Window.window
        function onVisibleChanged() {
            if (!root.Window.window.visible)
                root.pauseIfOpen()
        }
        function onVisibilityChanged() {
            if (root.Window.window.visibility === Window.Minimized)
                root.pauseIfOpen()
        }
    }
    Connections {
        target: Privacy
        function onLockedChanged() {
            if (Privacy.locked)
                root.pauseIfOpen()
        }
    }

    Timer {
        interval: 100
        repeat: true
        running: root.mine && !root.paused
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
            objectName: "recordPausedIcon"
            visible: root.paused
            name: "pause"
            color: Theme.muted
            size: Theme.px(14)
        }
        Icon {
            visible: root.mine && !root.paused
            name: "circle-fill"
            color: Theme.danger
            size: Theme.px(14)
            SequentialAnimation on opacity {
                running: root.mine && !root.paused && !App.motionReduced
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
            Accessible.name: App.tr(root.paused ? "record-paused-active" : "record-active", App.revision) + ", " + text
        }
        Rectangle {
            visible: root.mine && !root.paused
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
            text: root.errorText !== "" ? root.errorText
                : root.mine ? App.tr(Media.recordLimit ? "record-limit" : root.paused ? "record-paused" : "record-note", App.revision)
                : root.waitsElsewhere ? App.tr("record-elsewhere", App.revision) : ""
            color: root.errorText !== "" || (root.mine && Media.recordLimit) ? Theme.danger : Theme.muted
            font.pixelSize: Theme.fontSmall
            elide: Text.ElideRight
            wrapMode: Text.NoWrap
            Layout.fillWidth: true
            opacity: root.narrow && root.mine ? 0 : 1
            Accessible.role: Accessible.StaticText
            Accessible.name: text
            Accessible.ignored: opacity === 0
        }
        AppButton {
            objectName: "recordResume"
            visible: root.paused
            glyph: "microphone"
            text: root.narrow ? "" : Accessible.name
            Accessible.name: App.tr("record-resume", App.revision)
            ToolTip.text: Accessible.name
            ToolTip.visible: root.narrow && (hovered || visualFocus)
            enabled: root.usable
            onClicked: root.resume()
        }
        AppButton {
            objectName: "recordDiscard"
            visible: root.waitsElsewhere
            text: App.tr("record-discard", App.revision)
            onClicked: root.cancel()
        }
        AppButton {
            objectName: "recordCancel"
            visible: root.mine
            glyph: root.narrow ? "x" : ""
            text: root.narrow ? "" : Accessible.name
            Accessible.name: App.tr("record-cancel", App.revision)
            ToolTip.text: Accessible.name
            ToolTip.visible: root.narrow && (hovered || visualFocus)
            onClicked: root.cancel()
        }
        AppButton {
            objectName: "recordSend"
            visible: root.mine
            kind: "primary"
            glyph: "paper-plane-right"
            text: root.narrow ? "" : Accessible.name
            Accessible.name: App.tr("record-send", App.revision)
            ToolTip.text: Accessible.name
            ToolTip.visible: root.narrow && (hovered || visualFocus)
            enabled: root.usable && Media.recordMs >= 500
            onClicked: root.send()
        }
        IconButton {
            visible: !root.mine && !root.waitsElsewhere && root.errorText !== ""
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
