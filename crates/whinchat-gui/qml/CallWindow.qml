import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "CallUtil.js" as CallUtil
import "PanicKeys.js" as PanicKeys

// The window of one call: who, how long, how good the connection is, how well it is protected
// and what the other side can see of this computer; the participants as tiles (a grid or one
// speaker with a strip); the controls; a permanent banner while the screen is shared. When the
// call is over the window says why and can be closed. Closing a window while the call runs
// shrinks it to the small always-on-top window instead of ending anything: only the red button
// hangs up. (On Wayland a compositor may ignore "always on top"; the small window then is
// simply a small window.)
ApplicationWindow {
    id: root
    required property string account
    required property string callId
    // The call is over and the window may go.
    signal finished

    readonly property var live: CallUtil.find(Util.parse(Calls.callsJson), account, callId)
    property var last: live
    onLiveChanged: if (live) last = live
    readonly property var row: live || last
    readonly property bool over: live === null && last !== null
    readonly property var entry: over ? CallUtil.ended(Util.parse(Calls.logJson), account, callId) : null
    readonly property var accountInfo: (Util.parseObject(Calls.accountsJson) || {})[account] || null
    readonly property var caps: (Util.parseObject(Messaging.capsJson) || {})[account] || ({})
    readonly property var rules: Util.parseObject(Calls.rulesJson) || ({})
    readonly property bool videoCall: row !== null && row.kind === "video"
    // Video is negotiated at the start of a call: a voice call has no video track to switch on
    // or to share the screen on (no new offer, docs/calls.md).
    readonly property bool canVideo: caps.callVideo === true && rules.videoAllowed !== false && videoCall
    readonly property bool canShare: caps.callScreenShare === true && rules.screenShareAllowed === true && row !== null && row.state === "active" && videoCall
    // Shared (pictures flow) or asked (the system's dialog is open): in both the banner stays.
    readonly property bool sharing: row !== null && row.sharing === true
    readonly property bool sharingAsking: row !== null && row.sharingAsking === true
    readonly property var peers: row ? CallUtil.tiles(row) : []
    readonly property string peerName: row ? row.peer : ""
    property bool mini: false
    property bool speakerLayout: false
    property double now: Date.now()
    readonly property double elapsedMs: over ? (entry ? entry.durationMs : 0) : (row && row.activeMs > 0 ? now - row.activeMs : 0)
    readonly property string stateText: over ? App.tr(CallUtil.endKey(entry) || "call-end-hangup", App.revision)
        : row ? App.tr("call-state-" + row.state, App.revision) : ""
    readonly property string statusLine: stateText + (row && !over && row.state === "active" ? " · " + CallUtil.clock(elapsedMs) : "")

    width: mini ? Theme.px(340) : Theme.px(720)
    height: mini ? Theme.px(150) : Theme.px(520)
    minimumWidth: Theme.px(300)
    minimumHeight: Theme.px(130)
    visible: !Privacy.locked && row !== null
    flags: Qt.Window | (mini ? Qt.WindowStaysOnTopHint : 0)
    // A window of its own: it must show also while the main window is hidden in the tray.
    transientParent: null
    title: Privacy.locked || peerName === "" ? App.tr("call-window-title-neutral", App.revision)
        : App.trArgs("call-window-title", JSON.stringify({ name: peerName }), App.revision)
    color: Theme.canvas
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontBody

    function hangUp() {
        if (over)
            finished()
        else
            Calls.hangup(account, callId)
    }
    // The close button of a running call makes the window small and does not end the call. A
    // window that refuses to close would stop the program from quitting (and a session from
    // ending), so the close is accepted and a running call's window comes back at once.
    onClosing: close => {
        close.accepted = true
        if (over) {
            finished()
            return
        }
        mini = true
        Qt.callLater(() => {
            if (!root.over && root.row !== null && !Privacy.locked)
                root.show()
        })
    }
    // An ended call stays on screen for a moment, then the window goes by itself.
    Timer {
        interval: 12000
        running: root.over && !root.active
        onTriggered: root.finished()
    }
    Timer {
        interval: 1000
        repeat: true
        running: root.visible && root.row !== null && root.row.state === "active"
        onTriggered: root.now = Date.now()
    }
    Connections {
        target: Privacy
        function onLockedChanged() {
            if (Privacy.locked)
                CallDevices.pttPressed(false)
        }
    }
    onActiveChanged: if (!active) CallDevices.pttPressed(false)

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

    // Esc leaves the small window; in the big one it does nothing (a call is not ended by a
    // slip of a key).
    Shortcut {
        sequence: "Escape"
        enabled: root.mini
        onActivated: root.mini = false
    }

    // The picture of the window for the screenshot hook (`--view callActive`).
    readonly property alias content: scope
    FocusScope {
        id: scope
        anchors.fill: parent
        focus: true
        Rectangle {
            anchors.fill: parent
            color: Theme.canvas
        }
        // Push to talk: the key is held, the microphone is open (only while this window has the focus).
        Keys.onPressed: event => {
            if (!event.isAutoRepeat && CallUtil.isPtt(event.key, event.modifiers, CallDevices.pttKeyCode, CallDevices.pushToTalk)) {
                CallDevices.pttPressed(true)
                event.accepted = true
            }
        }
        Keys.onReleased: event => {
            if (!event.isAutoRepeat && CallDevices.pushToTalk && CallDevices.transmitting && event.key === CallDevices.pttKeyCode) {
                CallDevices.pttPressed(false)
                event.accepted = true
            }
        }

        ColumnLayout {
            anchors.fill: parent
            spacing: 0

            // Never hidden, never dismissable while the screen is shared (or asked for): it goes
            // only with the share. The stop button is always on it, also in the small window.
            Rectangle {
                objectName: "sharingBanner"
                visible: (root.sharing || root.sharingAsking) && !root.over
                Layout.fillWidth: true
                implicitHeight: bannerRow.implicitHeight + 2 * Theme.s2
                color: Theme.warnBg
                Accessible.role: Accessible.AlertMessage
                Accessible.name: root.sharing ? App.tr("call-sharing-banner", App.revision) : App.tr("call-sharing-asking", App.revision)
                RowLayout {
                    id: bannerRow
                    anchors.fill: parent
                    anchors.leftMargin: Theme.s3
                    anchors.rightMargin: Theme.s2
                    anchors.topMargin: Theme.s1
                    anchors.bottomMargin: Theme.s1
                    spacing: Theme.s2
                    Icon {
                        name: "monitor-arrow-up"
                        color: Theme.warn
                    }
                    Txt {
                        objectName: "sharingText"
                        text: root.sharing ? App.tr("call-sharing-banner", App.revision) : App.tr("call-sharing-asking", App.revision)
                        font.bold: true
                        color: Theme.warn
                        wrapMode: Text.WordWrap
                        Layout.fillWidth: true
                    }
                    AppButton {
                        objectName: "sharingStop"
                        text: root.sharing ? App.tr("call-sharing-stop", App.revision) : App.tr("call-sharing-cancel", App.revision)
                        onClicked: Calls.setScreenShare(root.account, root.callId, false)
                    }
                }
            }

            // Why a share did not start or ended (refused, dialog closed, stream ended).
            Txt {
                objectName: "screenNote"
                visible: root.row !== null && !root.over && !root.sharing && !root.sharingAsking && (root.row.screenNote || "") !== ""
                text: root.row && root.row.screenNote ? App.tr(root.row.screenNote, App.revision) : ""
                wrapMode: Text.WordWrap
                color: Theme.muted
                Layout.fillWidth: true
                Layout.margins: Theme.s2
                Accessible.role: Accessible.AlertMessage
                Accessible.name: text
            }

            // The small window: name, time, the protection and the three controls that matter.
            RowLayout {
                objectName: "miniBar"
                visible: root.mini
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.margins: Theme.s3
                spacing: Theme.s3
                Avatar {
                    name: root.peerName
                    size: Theme.px(44)
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: Theme.s1
                    Txt {
                        text: root.peerName
                        font.bold: true
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                    Txt {
                        text: root.statusLine
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                        elide: Text.ElideRight
                        Layout.fillWidth: true
                        Accessible.role: Accessible.AlertMessage
                    }
                    RowLayout {
                        spacing: Theme.s2
                        CallSecurityBadge {
                            security: root.row ? root.row.security : "none"
                            showLabel: false
                        }
                        CallQuality {
                            quality: root.row ? root.row.quality : "unknown"
                            rttMs: root.row && root.row.rttMs !== null ? root.row.rttMs : -1
                        }
                    }
                }
                CallButton {
                    glyph: root.row && root.row.muted ? "microphone-slash" : "microphone"
                    tip: App.tr(root.row && root.row.muted ? "call-unmute" : "call-mute", App.revision)
                    active: root.row !== null && root.row.muted
                    diameter: Theme.px(40)
                    visible: !root.over
                    onClicked: Calls.setMute(root.account, root.callId, !(root.row && root.row.muted))
                }
                CallButton {
                    glyph: "picture-in-picture"
                    tip: App.tr("call-mini-back", App.revision)
                    diameter: Theme.px(40)
                    onClicked: root.mini = false
                }
                CallButton {
                    glyph: "phone-disconnect"
                    tip: App.tr(root.over ? "call-close" : "call-hangup", App.revision)
                    kind: "danger"
                    diameter: Theme.px(40)
                    onClicked: root.hangUp()
                }
            }

            // The full window.
            ColumnLayout {
                visible: !root.mini
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.margins: Theme.s4
                spacing: Theme.s3

                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.s3
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 0
                        Txt {
                            text: root.peerName
                            font.bold: true
                            font.pixelSize: Theme.fontLarge
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                            Accessible.role: Accessible.Heading
                        }
                        RowLayout {
                            spacing: Theme.s2
                            AccountDot {
                                visible: root.accountInfo !== null
                                accountColor: root.accountInfo ? root.accountInfo.color : Theme.muted
                                abbr: root.accountInfo ? root.accountInfo.abbr : ""
                                label: root.accountInfo ? root.accountInfo.name : ""
                                size: Theme.px(12)
                            }
                            Txt {
                                objectName: "callStatus"
                                text: root.statusLine
                                color: root.over && root.entry && root.entry.reason !== "hangup" ? Theme.danger : Theme.muted
                                font.pixelSize: Theme.fontSmall
                                Layout.fillWidth: true
                                // A change of state is read out.
                                Accessible.role: Accessible.AlertMessage
                                Accessible.name: root.statusLine
                            }
                        }
                    }
                    CallQuality {
                        visible: !root.over
                        quality: root.row ? root.row.quality : "unknown"
                        rttMs: root.row && root.row.rttMs !== null ? root.row.rttMs : -1
                    }
                    CallSecurityBadge {
                        objectName: "callSecurity"
                        visible: !root.over
                        security: root.row ? root.row.security : "none"
                    }
                }
                CallConnectionNotice {
                    visible: !root.over && (connection === "direct" || connection === "relayed" || hideIp)
                    connection: root.row ? root.row.connection : "unknown"
                    hideIp: root.row ? root.row.hideIp === true : false
                    Layout.fillWidth: true
                }
                // An ended call says why, in words.
                Rectangle {
                    objectName: "endedNote"
                    visible: root.over
                    Layout.fillWidth: true
                    implicitHeight: endText.implicitHeight + 2 * Theme.s3
                    radius: Theme.radiusM
                    color: root.entry && root.entry.reason !== "hangup" && root.entry.outcome !== "missed" ? Theme.dangerBg : Theme.card
                    border.color: Theme.line
                    Txt {
                        id: endText
                        anchors.fill: parent
                        anchors.margins: Theme.s3
                        text: root.stateText
                    }
                }

                // The tiles.
                Item {
                    id: stage
                    visible: !root.over
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    readonly property bool strip: root.speakerLayout && root.peers.length > 1
                    readonly property int n: root.peers.length + (selfTile.shown ? 1 : 0)
                    readonly property int cols: Math.max(1, Math.ceil(Math.sqrt(n)))
                    readonly property int rowsN: Math.max(1, Math.ceil(n / cols))

                    // The grid: every participant the same size.
                    GridLayout {
                        anchors.fill: parent
                        visible: !stage.strip
                        columns: stage.cols
                        columnSpacing: Theme.s2
                        rowSpacing: Theme.s2
                        Repeater {
                            model: root.peers
                            delegate: CallTile {
                                required property var modelData
                                account: root.account
                                callId: root.callId
                                name: modelData.name
                                video: root.row !== null && root.row.kind === "video" && root.row.state === "active"
                                Layout.fillWidth: true
                                Layout.fillHeight: true
                                Layout.preferredWidth: 1
                                Layout.preferredHeight: 1
                            }
                        }
                        CallTile {
                            id: selfTile
                            readonly property bool shown: root.row !== null && (root.row.videoOn === true || CallDevices.cameraOpen) && !root.over
                            visible: shown && !stage.strip
                            self: true
                            name: ""
                            video: shown
                            muted: root.row !== null && root.row.muted
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            Layout.preferredWidth: 1
                            Layout.preferredHeight: 1
                        }
                    }
                    // One speaker (the first participant) large, the others and the own picture in a strip.
                    ColumnLayout {
                        anchors.fill: parent
                        visible: stage.strip
                        spacing: Theme.s2
                        CallTile {
                            account: root.account
                            callId: root.callId
                            name: root.peers.length > 0 ? root.peers[0].name : ""
                            video: root.row !== null && root.row.kind === "video" && root.row.state === "active"
                            speaking: true
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                        }
                        RowLayout {
                            Layout.fillWidth: true
                            Layout.preferredHeight: Theme.px(76)
                            spacing: Theme.s2
                            Repeater {
                                model: root.peers.slice(1)
                                delegate: CallTile {
                                    required property var modelData
                                    account: root.account
                                    callId: root.callId
                                    name: modelData.name
                                    small: true
                                    Layout.preferredWidth: Theme.px(120)
                                    Layout.fillHeight: true
                                }
                            }
                            CallTile {
                                visible: selfTile.shown
                                self: true
                                video: true
                                small: true
                                muted: root.row !== null && root.row.muted
                                Layout.preferredWidth: Theme.px(120)
                                Layout.fillHeight: true
                            }
                            Item { Layout.fillWidth: true }
                        }
                    }
                }
                Item {
                    visible: root.over
                    Layout.fillHeight: true
                }

                // The controls.
                RowLayout {
                    objectName: "callControls"
                    Layout.alignment: Qt.AlignHCenter
                    spacing: Theme.s3
                    CallButton {
                        objectName: "muteButton"
                        visible: !root.over
                        glyph: root.row && root.row.muted ? "microphone-slash" : "microphone"
                        tip: App.tr(root.row && root.row.muted ? "call-unmute" : "call-mute", App.revision)
                        active: root.row !== null && root.row.muted
                        onClicked: Calls.setMute(root.account, root.callId, !(root.row && root.row.muted))
                    }
                    CallButton {
                        objectName: "cameraButton"
                        visible: !root.over && root.canVideo
                        glyph: root.row && root.row.videoOn ? "video-camera" : "video-camera-slash"
                        tip: App.tr(root.row && root.row.videoOn ? "call-camera-off" : "call-camera-on", App.revision)
                        active: root.row !== null && !root.row.videoOn
                        onClicked: Calls.setVideo(root.account, root.callId, !(root.row && root.row.videoOn))
                    }
                    CallButton {
                        objectName: "shareButton"
                        visible: !root.over && (root.canShare || root.sharing || root.sharingAsking)
                        glyph: "monitor-arrow-up"
                        tip: App.tr(root.sharing || root.sharingAsking ? "call-share-stop" : "call-share-start", App.revision)
                        active: root.sharing || root.sharingAsking
                        onClicked: Calls.setScreenShare(root.account, root.callId, !(root.sharing || root.sharingAsking))
                    }
                    CallButton {
                        objectName: "layoutButton"
                        visible: !root.over && root.peers.length > 1
                        glyph: root.speakerLayout ? "squares-four" : "user"
                        tip: App.tr(root.speakerLayout ? "call-layout-grid" : "call-layout-speaker", App.revision)
                        onClicked: root.speakerLayout = !root.speakerLayout
                    }
                    CallButton {
                        objectName: "miniButton"
                        visible: !root.over
                        glyph: "picture-in-picture"
                        tip: App.tr("call-mini", App.revision)
                        onClicked: root.mini = true
                    }
                    CallButton {
                        objectName: "hangupButton"
                        glyph: "phone-disconnect"
                        tip: App.tr(root.over ? "call-close" : "call-hangup", App.revision)
                        kind: "danger"
                        onClicked: root.hangUp()
                    }
                }
            }
        }
    }
}
