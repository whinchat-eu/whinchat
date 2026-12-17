import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// An image, GIF or link preview that lives on another server. While
// `App.loadExternalOnClick` is on and the message is not unlocked it is only a
// placeholder with a "Load" button: nothing is fetched before the click.
Rectangle {
    id: root
    property string url
    property string kind: "link"            // image, gif or link
    property string messageId
    property string accountId: App.currentAccountId
    property string convId: App.currentConvId
    property bool unlocked: false
    property color fg: Theme.text
    property color fgMuted: Theme.muted
    property color panelColor: Theme.hover
    readonly property bool allowed: !App.loadExternalOnClick || unlocked
    readonly property string host: Util.hostOf(url)
    readonly property bool failed: (img.visible && img.status === Image.Error) || (anim.visible && anim.status === Image.Error)

    implicitWidth: Theme.px(280)
    implicitHeight: allowed ? (kind === "link" || failed ? card.implicitHeight : Math.max(60, img.height + anim.height)) : card.implicitHeight
    radius: Theme.radiusM
    color: panelColor
    clip: true

    RowLayout {
        id: card
        visible: !root.allowed || root.kind === "link" || root.failed
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.margins: Theme.s3
        height: implicitHeight
        spacing: Theme.s3
        Icon {
            name: root.kind === "link" ? "link" : "warning-circle"
            color: root.fgMuted
            Layout.alignment: Qt.AlignVCenter
        }
        ColumnLayout {
            spacing: 0
            Layout.fillWidth: true
            Layout.topMargin: Theme.s2
            Layout.bottomMargin: Theme.s2
            Txt {
                text: root.failed ? App.tr("external-failed", App.revision)
                    : App.trArgs(root.allowed ? "external-link-from" : root.kind === "link" ? "external-preview-from" : "external-image-from",
                                 JSON.stringify({ host: root.host }), App.revision)
                color: root.fg
                font.bold: true
                Layout.fillWidth: true
            }
            Txt {
                visible: root.allowed && root.kind === "link"
                text: root.url
                color: root.fgMuted
                font.pixelSize: Theme.fontSmall
                elide: Text.ElideMiddle
                wrapMode: Text.NoWrap
                Layout.fillWidth: true
            }
            Txt {
                visible: !root.allowed
                text: App.tr("external-hint", App.revision)
                color: root.fgMuted
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
            }
        }
        AppButton {
            visible: !root.allowed
            text: App.tr("external-load", App.revision)
            Accessible.name: App.trArgs("external-load-named", JSON.stringify({ host: root.host }), App.revision)
            onClicked: App.unlockExternal(root.accountId, root.convId, root.messageId)
        }
    }
    // Only created once allowed, so no request leaves before the click.
    Image {
        id: img
        visible: root.allowed && root.kind === "image"
        source: visible ? root.url : ""
        width: Math.min(root.width, implicitWidth > 0 ? implicitWidth : root.width)
        fillMode: Image.PreserveAspectFit
        asynchronous: true
        Accessible.name: App.trArgs("external-image-from", JSON.stringify({ host: root.host }), App.revision)
    }
    AnimatedImage {
        id: anim
        visible: root.allowed && root.kind === "gif"
        playing: !Theme.reducedMotion
        source: visible ? root.url : ""
        width: Math.min(root.width, implicitWidth > 0 ? implicitWidth : root.width)
        fillMode: Image.PreserveAspectFit
        Accessible.name: App.trArgs("external-image-from", JSON.stringify({ host: root.host }), App.revision)
    }
}
