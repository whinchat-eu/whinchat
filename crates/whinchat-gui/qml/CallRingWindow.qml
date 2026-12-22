import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "CallUtil.js" as CallUtil

// The ring: a small window on top of the others for an incoming call that rings out loud (the
// rules for notifications let it: not muted, not do not disturb, not held back by a focus
// profile; an alarm contact breaks through). Enter answers, Esc silences the ring and leaves the
// call in the call list (it can still be answered there until it runs out), the buttons answer,
// answer with sound only (video calls) or decline. Nothing here opens a device: that happens
// after "Accept". While the lock screen is on, no window is shown (a neutral notification is the core's).
ApplicationWindow {
    id: root
    // Calls the person silenced with Esc (by id).
    property var silenced: ({})
    readonly property var rings: Util.parse(Calls.callsJson).filter(c => c.state === "ringing" && !c.silent && !silenced[c.account + "|" + c.call])
    readonly property var current: rings.length > 0 ? rings[0] : null
    readonly property var accountInfo: current ? ((Util.parseObject(Calls.accountsJson) || {})[current.account] || null) : null
    readonly property var rules: Util.parseObject(Calls.rulesJson) || ({})
    readonly property var caps: current ? ((Util.parseObject(Messaging.capsJson) || {})[current.account] || ({})) : ({})
    readonly property bool video: current !== null && current.kind === "video"
    // A video call may be answered with sound only; a policy or backend without video forces it.
    readonly property bool videoPossible: caps.callVideo === true && rules.videoAllowed !== false
    readonly property string kindText: App.tr(video ? "call-ring-title-video" : "call-ring-title-audio", App.revision)
    readonly property string who: current ? current.peer : ""

    function accept(kind) {
        if (current)
            Calls.accept(current.account, current.call, kind)
    }
    function decline() {
        if (current)
            Calls.decline(current.account, current.call)
    }
    function silence() {
        if (!current)
            return
        const s = Object.assign({}, silenced)
        s[current.account + "|" + current.call] = true
        silenced = s
    }

    readonly property int wanted: col.implicitHeight + 2 * Theme.s5
    width: Theme.px(420)
    height: wanted
    minimumWidth: Theme.px(320)
    minimumHeight: wanted
    maximumHeight: wanted
    flags: Qt.Dialog | Qt.WindowStaysOnTopHint
    // A window of its own: it must show also while the main window is hidden in the tray.
    transientParent: null
    visible: current !== null && !Privacy.locked
    title: App.tr("call-ring-window", App.revision)
    color: Theme.canvas
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontBody
    // The close button silences the ring, as Esc does. The close is not refused: a window that
    // refuses would stop the program from quitting.
    onClosing: close => {
        close.accepted = true
        silence()
    }
    // The ring sound is the device layer's: it plays through the chosen speaker, only when the
    // person wants it, and stops with the window.
    readonly property bool ringing: visible && rules.prefs !== undefined && rules.prefs.ringSound === true
    onRingingChanged: {
        if (ringing)
            CallDevices.playRing(rules.prefs.ringVolume)
        else
            CallDevices.stopRing()
    }

    palette {
        window: Theme.canvas
        windowText: Theme.text
        base: Theme.card
        text: Theme.text
        button: Theme.card
        buttonText: Theme.text
        highlight: Theme.accent
        highlightedText: Theme.accentText
        dark: Theme.muted
        mid: Theme.line
        light: Theme.card
        toolTipBase: Theme.sidebar
        toolTipText: Theme.sidebarText
    }

    readonly property alias content: scope
    FocusScope {
        id: scope
        anchors.fill: parent
        focus: true
        Rectangle {
            anchors.fill: parent
            color: Theme.canvas
        }
        Keys.onEscapePressed: root.silence()
        Keys.onReturnPressed: if (!acceptButton.activeFocus && !declineButton.activeFocus && !audioButton.activeFocus) root.accept(root.current ? root.current.kind : "audio")
        Keys.onEnterPressed: if (!acceptButton.activeFocus && !declineButton.activeFocus && !audioButton.activeFocus) root.accept(root.current ? root.current.kind : "audio")

        ColumnLayout {
            id: col
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            anchors.margins: Theme.s5
            spacing: Theme.s3
            Avatar {
                name: root.who
                size: Theme.px(72)
                Layout.alignment: Qt.AlignHCenter
            }
            Txt {
                objectName: "ringWho"
                text: root.who !== "" ? root.who : App.tr("call-ring-neutral", App.revision)
                font.bold: true
                font.pixelSize: Theme.fontTitle
                horizontalAlignment: Text.AlignHCenter
                Layout.fillWidth: true
                // Read out as soon as the window appears.
                Accessible.role: Accessible.AlertMessage
                Accessible.name: root.kindText + (root.who !== "" ? ": " + root.who : "")
            }
            Txt {
                objectName: "ringKind"
                text: root.kindText
                color: Theme.muted
                horizontalAlignment: Text.AlignHCenter
                Layout.fillWidth: true
            }
            RowLayout {
                visible: root.accountInfo !== null
                Layout.alignment: Qt.AlignHCenter
                spacing: Theme.s2
                AccountDot {
                    accountColor: root.accountInfo ? root.accountInfo.color : Theme.muted
                    abbr: root.accountInfo ? root.accountInfo.abbr : ""
                    label: root.accountInfo ? root.accountInfo.name : ""
                    size: Theme.px(14)
                }
                Txt {
                    objectName: "ringAccount"
                    text: root.accountInfo ? App.trArgs("call-ring-via", JSON.stringify({ account: root.accountInfo.name }), App.revision) : ""
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                }
            }
            Txt {
                visible: root.rings.length > 1
                text: App.trArgs("call-ring-more", JSON.stringify({ n: root.rings.length - 1 }), App.revision)
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
                horizontalAlignment: Text.AlignHCenter
                Layout.fillWidth: true
            }
            RowLayout {
                Layout.fillWidth: true
                Layout.topMargin: Theme.s2
                spacing: Theme.s2
                AppButton {
                    id: declineButton
                    objectName: "declineButton"
                    text: App.tr("call-decline", App.revision)
                    glyph: "phone-disconnect"
                    kind: "danger"
                    Layout.fillWidth: true
                    onClicked: root.decline()
                }
                AppButton {
                    id: acceptButton
                    objectName: "acceptButton"
                    text: App.tr("call-accept", App.revision)
                    glyph: root.video && root.videoPossible ? "video-camera" : "phone"
                    kind: "primary"
                    Layout.fillWidth: true
                    onClicked: root.accept(root.video && !root.videoPossible ? "audio" : (root.current ? root.current.kind : "audio"))
                }
            }
            AppButton {
                id: audioButton
                objectName: "acceptAudioButton"
                visible: root.video && root.videoPossible
                text: App.tr("call-accept-audio", App.revision)
                glyph: "phone"
                Layout.fillWidth: true
                onClicked: root.accept("audio")
            }
            Txt {
                text: App.tr("call-ring-hint", App.revision)
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
                horizontalAlignment: Text.AlignHCenter
                Layout.fillWidth: true
            }
        }
    }
}
