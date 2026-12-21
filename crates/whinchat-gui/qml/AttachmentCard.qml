import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// One file of a message: the icon of its kind, name, size, a preview for pictures and a
// download button. The file is fetched only when the person asks (the button, or the
// message menu); the preview is a small picture the decoder process made, never the file.
// `attachment` is one entry of the `attachmentsJson` role: {id, name, size, mime, kind, thumb}.
Rectangle {
    id: root
    property var attachment: ({})
    property string accountId
    property string convId
    property string messageId
    property bool canDownload: true
    // A download of this file runs (the transfer bar shows how far), or it was saved to `savedPath`.
    property bool busy: false
    property string savedPath: ""
    property color fg: Theme.text
    property color fgMuted: Theme.muted
    property color panelColor: Theme.hover
    signal downloadRequested(var attachment)
    // The picture opens in the viewer (MediaViewer.qml): by the button, or a click on the preview.
    signal viewRequested(var attachment)

    readonly property string kind: attachment.kind || "other"
    readonly property string key: Messaging.thumbnailKey(accountId, convId, messageId, String(attachment.id))
    readonly property string preview: kind === "image" && attachment.thumb === true
        ? Messaging.thumbnailUrl(key, Messaging.thumbsRevision) : ""
    readonly property string sizeText: attachment.size > 0 ? Util.bytesText(attachment.size) : ""
    readonly property string glyph: ({ image: "file-image", audio: "file-audio", video: "file-video",
                                       document: "file-text" })[kind] || "file"

    implicitWidth: Math.min(Theme.px(300), Math.max(Theme.px(200), info.implicitWidth + Theme.control + 2 * Theme.s3))
    implicitHeight: col.implicitHeight + 2 * Theme.s2
    radius: Theme.radiusM
    color: panelColor
    Accessible.role: Accessible.Grouping
    Accessible.name: App.trArgs("attach-card-name", JSON.stringify({ name: attachment.name || "", size: sizeText,
                                kind: App.tr("attach-kind-" + kind, App.revision) }), App.revision)

    Component.onCompleted: if (kind === "image" && attachment.thumb === true)
        Messaging.requestThumbnail(accountId, convId, messageId, String(attachment.id))

    ColumnLayout {
        id: col
        anchors.fill: parent
        anchors.margins: Theme.s2
        spacing: Theme.s2
        Image {
            id: pic
            visible: root.preview !== ""
            source: root.preview
            asynchronous: true
            cache: false
            fillMode: Image.PreserveAspectFit
            sourceSize.width: Theme.px(320)
            sourceSize.height: Theme.px(240)
            Layout.preferredWidth: Math.min(implicitWidth, Theme.px(260))
            Layout.preferredHeight: implicitWidth > 0 ? Math.min(implicitHeight * Layout.preferredWidth / implicitWidth, Theme.px(200)) : 0
            Layout.alignment: Qt.AlignHCenter
            Accessible.role: Accessible.Graphic
            Accessible.name: App.trArgs("attach-preview", JSON.stringify({ name: root.attachment.name || "" }), App.revision)
            MouseArea {
                objectName: "previewArea"
                anchors.fill: parent
                cursorShape: Qt.PointingHandCursor
                onClicked: root.viewRequested(root.attachment)
            }
        }
        RowLayout {
            spacing: Theme.s2
            Layout.fillWidth: true
            Icon {
                name: root.glyph
                color: root.fgMuted
                size: Theme.px(28)
            }
            ColumnLayout {
                id: info
                spacing: 0
                Layout.fillWidth: true
                Txt {
                    text: root.attachment.name || ""
                    color: root.fg
                    font.bold: true
                    elide: Text.ElideMiddle
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                Txt {
                    text: root.savedPath !== "" ? App.trArgs("attach-saved", JSON.stringify({ path: root.savedPath }), App.revision)
                        : root.sizeText
                    color: root.fgMuted
                    font.pixelSize: Theme.fontSmall
                    elide: Text.ElideMiddle
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
            }
            IconButton {
                objectName: "viewButton"
                visible: root.kind === "image"
                glyph: "images"
                focusPolicy: Qt.ClickFocus
                iconColor: root.fg
                tip: App.trArgs("attach-view", JSON.stringify({ name: root.attachment.name || "" }), App.revision)
                onClicked: root.viewRequested(root.attachment)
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
    }
}
