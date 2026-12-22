import QtQuick
import eu.whinchat.app

// One participant of a call: the picture of the camera (or the shared screen) when there is one,
// else the avatar and the name. The picture is the newest frame the core holds, asked for ten
// times a second while the tile is shown. `self` is the own tile, which shows the camera preview of
// the device layer instead.
Rectangle {
    id: root
    property string account
    property string callId
    property string name
    property bool self: false
    property bool video: false
    property bool muted: false
    property bool speaking: false
    // The tile is drawn small (a strip or a corner).
    property bool small: false
    property int tick: 0
    readonly property string source: !video ? ""
        : self ? (CallDevices.cameraOpen ? CallDevices.previewUrl(CallDevices.previewRevision) : "")
        : Calls.frameUrl(account, callId, tick)

    radius: Theme.radiusM
    // A picture is shown on a dark ground (the bars beside a picture of another shape).
    color: source !== "" ? Theme.sidebar : Theme.card
    border.width: speaking ? 3 : 1
    border.color: speaking ? Theme.accent : Theme.line
    clip: true
    implicitWidth: Theme.px(small ? 120 : 320)
    implicitHeight: Theme.px(small ? 68 : 180)
    Accessible.role: Accessible.Grouping
    Accessible.name: name + (muted ? ", " + App.tr("call-tile-muted", App.revision) : "")
        + (video ? "" : ", " + App.tr("call-tile-camera-off", App.revision))

    Timer {
        interval: 100
        repeat: true
        running: root.video && !root.self && root.visible
        onTriggered: root.tick++
    }
    Image {
        anchors.fill: parent
        visible: root.source !== ""
        source: root.source
        cache: false
        asynchronous: false
        fillMode: Image.PreserveAspectFit
        Accessible.ignored: true
    }
    Avatar {
        visible: root.source === ""
        anchors.centerIn: parent
        name: root.self ? App.tr("call-self", App.revision) : root.name
        size: Math.min(root.width, root.height) * 0.45
    }
    Rectangle {
        anchors.left: parent.left
        anchors.bottom: parent.bottom
        anchors.margins: Theme.s1
        radius: Theme.radiusS
        color: Theme.canvas
        opacity: 0.9
        width: label.implicitWidth + 2 * Theme.s2 + (root.muted ? Theme.iconSize : 0)
        height: label.implicitHeight + Theme.s1
        Row {
            anchors.centerIn: parent
            spacing: Theme.s1
            Icon {
                visible: root.muted
                name: "microphone-slash"
                size: Theme.px(14)
                anchors.verticalCenter: parent.verticalCenter
            }
            Txt {
                id: label
                text: root.self ? App.tr("call-self", App.revision) : root.name
                font.pixelSize: Theme.fontSmall
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
                width: Math.min(implicitWidth, root.width - 3 * Theme.s3)
                anchors.verticalCenter: parent.verticalCenter
            }
        }
    }
}
