import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// A voice message in a bubble: play or pause, the waveform (a click or the arrow keys seek), the time,
// the speed and the download. The sound is fetched and decoded by the decoder process only
// when the person presses play (`Media.loadVoice`), then it plays at once.
// `attachment` is one entry of the `attachmentsJson` role: {id, name, size, mime, kind, voice}.
Rectangle {
    id: root
    property var attachment: ({})
    property string accountId
    property string convId
    property string messageId
    property bool canDownload: true
    property bool busy: false
    property color fg: Theme.text
    property color fgMuted: Theme.muted
    property color panelColor: Theme.hover
    signal downloadRequested(var attachment)

    readonly property string key: Media.fileKey(accountId, convId, messageId, String(attachment.id))
    readonly property var info: Util.parseObject(Media.voiceInfo(key, Media.revision)) || ({ state: "none" })
    readonly property bool ready: info.state === "ready"
    readonly property bool loading: info.state === "loading"
    readonly property int durationMs: ready ? info.durationMs : 0
    readonly property bool mine: Media.playingKey === key
    readonly property bool sounding: mine && Media.playing
    readonly property bool halted: mine && Media.paused
    readonly property int positionMs: mine ? Media.positionMs : 0
    // Pressed play before the sound was there: it starts when it arrives.
    property bool wantPlay: false
    property bool tried: false
    readonly property string failure: info.state === "failed" ? String(info.reason || "")
        : tried && Media.playError !== "" ? App.tr(Media.playError, App.revision) : ""

    function mmss(ms) {
        const s = Math.max(0, Math.round(ms / 1000))
        return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0")
    }
    function toggle() {
        tried = true
        if (sounding) {
            Media.pause()
        } else if (halted) {
            Media.resume()
        } else if (ready) {
            Media.play(key, 0)
        } else if (!loading) {
            wantPlay = true
            Media.loadVoice(accountId, convId, messageId, String(attachment.id))
        } else {
            wantPlay = true
        }
    }
    function seekTo(ms) {
        if (!ready)
            return
        tried = true
        const at = Math.max(0, Math.min(durationMs, ms))
        if (mine)
            Media.seek(at)
        else
            Media.play(key, at)
    }
    onReadyChanged: if (ready && wantPlay) {
        wantPlay = false
        Media.play(key, 0)
    }
    onFailureChanged: if (info.state === "failed") wantPlay = false

    implicitWidth: Math.min(Theme.px(300), Math.max(Theme.px(240), Theme.px(200) + 2 * Theme.s3))
    implicitHeight: col.implicitHeight + 2 * Theme.s2
    radius: Theme.radiusM
    color: panelColor
    Accessible.role: Accessible.Grouping
    Accessible.name: App.trArgs("voice-card-name", JSON.stringify({ duration: ready ? mmss(durationMs) : "" }), App.revision)

    Timer {
        interval: 100
        repeat: true
        running: root.sounding
        onTriggered: Media.poll()
    }

    ColumnLayout {
        id: col
        anchors.fill: parent
        anchors.margins: Theme.s2
        spacing: Theme.s1
        RowLayout {
            spacing: Theme.s2
            Layout.fillWidth: true
            IconButton {
                objectName: "voicePlay"
                glyph: root.sounding ? "pause" : "play"
                iconColor: root.fg
                focusPolicy: Qt.StrongFocus
                tip: root.sounding ? App.tr("voice-pause", App.revision) : App.tr("voice-play", App.revision)
                onClicked: root.toggle()
            }
            Item {
                id: wave
                objectName: "voiceWave"
                Layout.fillWidth: true
                implicitHeight: Theme.px(36)
                enabled: root.ready
                activeFocusOnTab: true
                Accessible.role: Accessible.Slider
                Accessible.name: App.tr("voice-position", App.revision)
                Accessible.description: root.mmss(root.positionMs) + " / " + root.mmss(root.durationMs)
                Keys.onLeftPressed: root.seekTo(root.positionMs - 5000)
                Keys.onRightPressed: root.seekTo(root.positionMs + 5000)
                Rectangle {
                    visible: wave.activeFocus
                    anchors.fill: parent
                    color: "transparent"
                    border.width: 2
                    border.color: Theme.focus
                    radius: Theme.radiusS
                }
                Row {
                    id: bars
                    anchors.fill: parent
                    anchors.margins: Theme.px(2)
                    spacing: Theme.px(2)
                    Repeater {
                        model: root.ready ? root.info.peaks : 48
                        delegate: Rectangle {
                            required property var modelData
                            required property int index
                            readonly property int count: root.ready ? root.info.peaks.length : 48
                            readonly property real level: root.ready ? modelData / 255 : 0.15
                            width: Math.max(1, (bars.width - (count - 1) * bars.spacing) / count)
                            height: Math.max(Theme.px(3), bars.height * level)
                            y: (bars.height - height) / 2
                            radius: width / 2
                            color: root.durationMs > 0 && (index + 0.5) / count <= root.positionMs / root.durationMs ? root.fg : root.fgMuted
                            opacity: root.ready ? 1 : 0.5
                        }
                    }
                }
                MouseArea {
                    anchors.fill: parent
                    enabled: root.ready
                    cursorShape: Qt.PointingHandCursor
                    onClicked: mouse => {
                        wave.forceActiveFocus()
                        root.seekTo(mouse.x / width * root.durationMs)
                    }
                }
            }
            IconButton {
                visible: root.canDownload
                enabled: !root.busy
                glyph: "download-simple"
                focusPolicy: Qt.ClickFocus
                iconColor: root.fg
                tip: App.trArgs("attach-download", JSON.stringify({ name: root.attachment.name || "" }), App.revision)
                onClicked: root.downloadRequested(root.attachment)
            }
        }
        RowLayout {
            spacing: Theme.s2
            Layout.fillWidth: true
            Txt {
                objectName: "voiceTime"
                text: root.loading ? App.tr("voice-loading", App.revision)
                    : root.ready ? (root.mine ? root.mmss(root.positionMs) + " / " : "") + root.mmss(root.durationMs)
                    : root.attachment.size > 0 ? Util.bytesText(root.attachment.size) : ""
                color: root.fgMuted
                font.pixelSize: Theme.fontSmall
                wrapMode: Text.NoWrap
                Layout.fillWidth: true
            }
            Rectangle {
                id: speedBox
                objectName: "voiceSpeed"
                visible: root.ready
                implicitWidth: speedText.implicitWidth + 2 * Theme.s2
                implicitHeight: Theme.px(24)
                radius: Theme.radiusS
                color: speedArea.containsMouse ? Theme.press : "transparent"
                border.width: activeFocus ? 2 : 1
                border.color: activeFocus ? Theme.focus : root.fgMuted
                activeFocusOnTab: true
                Accessible.role: Accessible.Button
                Accessible.name: App.trArgs("voice-speed", JSON.stringify({ speed: Media.speed }), App.revision)
                Accessible.onPressAction: speedBox.next()
                Keys.onReturnPressed: next()
                Keys.onEnterPressed: next()
                Keys.onSpacePressed: next()
                function next() {
                    Media.setPlaybackSpeed(Media.speed < 1.25 ? 1.5 : Media.speed < 1.75 ? 2 : 1)
                }
                Txt {
                    id: speedText
                    anchors.centerIn: parent
                    text: String(Media.speed) + "×"
                    color: root.fg
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.NoWrap
                }
                MouseArea {
                    id: speedArea
                    anchors.fill: parent
                    hoverEnabled: true
                    onClicked: speedBox.next()
                }
            }
        }
        Txt {
            objectName: "voiceError"
            visible: root.failure !== ""
            text: root.failure
            color: Theme.danger
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
            Accessible.role: Accessible.StaticText
            Accessible.name: text
        }
    }
}
