import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// A link preview of a backend that makes previews on its server. While
// `App.loadExternalOnClick` is on and the message is not unlocked it is only a
// placeholder with a "Load" button. QML never fetches a picture from a message's address:
// that would decode it in this process, outside the proxy rules and for every host of the
// message at once (pictures go through the decoder, link previews through LinkPreviewCard).
Rectangle {
    id: root
    property string url
    property string messageId
    property string accountId: App.currentAccountId
    property string convId: App.currentConvId
    property bool unlocked: false
    property color fg: Theme.text
    property color fgMuted: Theme.muted
    property color panelColor: Theme.hover
    readonly property bool allowed: !App.loadExternalOnClick || unlocked
    readonly property string host: Util.hostOf(url)

    implicitWidth: Theme.px(280)
    implicitHeight: card.implicitHeight
    radius: Theme.radiusM
    color: panelColor
    clip: true

    RowLayout {
        id: card
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.margins: Theme.s3
        height: implicitHeight
        spacing: Theme.s3
        Icon {
            name: "link"
            color: root.fgMuted
            Layout.alignment: Qt.AlignVCenter
        }
        ColumnLayout {
            spacing: 0
            Layout.fillWidth: true
            Layout.topMargin: Theme.s2
            Layout.bottomMargin: Theme.s2
            Txt {
                text: App.trArgs(root.allowed ? "external-link-from" : "external-preview-from",
                                 JSON.stringify({ host: root.host }), App.revision)
                color: root.fg
                font.bold: true
                Layout.fillWidth: true
            }
            Txt {
                visible: root.allowed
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
}
