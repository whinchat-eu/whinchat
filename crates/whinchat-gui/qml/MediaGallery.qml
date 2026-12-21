import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The files of one conversation, newest first: pictures as thumbnails, voice messages and audio
// with their length once they were played, everything else as a row. It lists what is loaded
// in the history of the open conversation (nothing is stored for it); older files appear when
// older messages are loaded. A picture opens in the viewer, any file can be saved, and each
// one has a way back to its message.
AppDialog {
    id: root
    property string accountId
    property string convId
    // "all", "image", "audio" or "other"
    property string filter: "all"
    property int shown: 40
    // The window reacts to these: the viewer, the folder dialog, the scroll to the message.
    signal imageRequested(string messageId, string attachmentId)
    signal saveRequested(string messageId, string attachmentId)
    signal jumpRequested(string messageId)

    readonly property var all: {
        Media.revision
        return visible ? Util.parse(Media.filesJson(accountId, convId)) : []
    }
    readonly property var files: all.filter(f => filter === "all" || kindOf(f) === filter)
    readonly property var counts: ({
        all: all.length,
        image: all.filter(f => kindOf(f) === "image").length,
        audio: all.filter(f => kindOf(f) === "audio").length,
        other: all.filter(f => kindOf(f) === "other").length })

    function kindOf(f) {
        return f.kind === "image" ? "image" : f.kind === "audio" ? "audio" : "other"
    }
    function show() {
        filter = "all"
        shown = 40
        open()
    }

    title: App.tr("gallery-title", App.revision)
    preferredWidth: Theme.px(560)
    onAboutToShow: shown = 40

    ChoiceRow {
        objectName: "galleryFilter"
        Layout.fillWidth: true
        current: root.filter
        choices: [
            { value: "all", label: App.trArgs("gallery-filter-all", JSON.stringify({ n: root.counts.all }), App.revision) },
            { value: "image", label: App.trArgs("gallery-filter-image", JSON.stringify({ n: root.counts.image }), App.revision) },
            { value: "audio", label: App.trArgs("gallery-filter-audio", JSON.stringify({ n: root.counts.audio }), App.revision) },
            { value: "other", label: App.trArgs("gallery-filter-other", JSON.stringify({ n: root.counts.other }), App.revision) }]
        onPicked: value => { root.filter = value; root.shown = 40 }
    }
    Txt {
        objectName: "galleryEmpty"
        visible: root.files.length === 0
        text: App.tr(root.all.length === 0 ? "gallery-empty" : "gallery-empty-filter", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
        Accessible.role: Accessible.StaticText
        Accessible.name: text
    }
    Repeater {
        model: root.files.slice(0, root.shown)
        delegate: Rectangle {
            id: row
            required property var modelData
            required property int index
            readonly property string fileKey: Media.fileKey(root.accountId, root.convId, String(modelData.messageId), String(modelData.attachmentId))
            readonly property string thumbKey: Messaging.thumbnailKey(root.accountId, root.convId, String(modelData.messageId), String(modelData.attachmentId))
            readonly property bool isImage: modelData.kind === "image"
            readonly property bool isVoice: modelData.voice === true
            readonly property var voice: isVoice ? (Util.parseObject(Media.voiceInfo(fileKey, Media.revision)) || ({})) : ({})
            readonly property string preview: isImage && modelData.thumb === true ? Messaging.thumbnailUrl(thumbKey, Messaging.thumbsRevision) : ""
            readonly property string kindName: isVoice ? "voice" : String(modelData.kind || "other")
            readonly property string detail: {
                const parts = []
                if (isVoice && voice.state === "ready")
                    parts.push(Math.floor(voice.durationMs / 60000) + ":" + String(Math.round(voice.durationMs / 1000) % 60).padStart(2, "0"))
                if (modelData.size > 0)
                    parts.push(Util.bytesText(modelData.size))
                parts.push(modelData.fromMe ? App.tr("message-from-me", App.revision) : String(modelData.sender))
                parts.push(Util.shortTime(modelData.sentAtMs))
                return parts.filter(p => p !== "").join(" · ")
            }
            Layout.fillWidth: true
            implicitHeight: line.implicitHeight + 2 * Theme.s2
            radius: Theme.radiusM
            color: Theme.hover
            Accessible.role: Accessible.ListItem
            Accessible.name: App.trArgs("gallery-row-name", JSON.stringify({ name: String(modelData.name), detail: detail,
                kind: App.tr("attach-kind-" + (isVoice ? "audio" : kindOf(modelData)), App.revision) }), App.revision)
            Component.onCompleted: if (isImage && modelData.thumb === true)
                Messaging.requestThumbnail(root.accountId, root.convId, String(modelData.messageId), String(modelData.attachmentId))

            RowLayout {
                id: line
                anchors.fill: parent
                anchors.margins: Theme.s2
                spacing: Theme.s2
                Item {
                    implicitWidth: Theme.px(56)
                    implicitHeight: Theme.px(56)
                    Image {
                        anchors.fill: parent
                        visible: row.preview !== ""
                        source: row.preview
                        asynchronous: true
                        cache: false
                        fillMode: Image.PreserveAspectCrop
                        sourceSize.width: Theme.px(112)
                        sourceSize.height: Theme.px(112)
                        Accessible.ignored: true
                    }
                    Icon {
                        visible: row.preview === ""
                        anchors.centerIn: parent
                        size: Theme.px(28)
                        color: Theme.muted
                        name: row.isVoice ? "microphone" : ({ image: "file-image", audio: "file-audio", video: "file-video", document: "file-text" })[row.kindName] || "file"
                    }
                }
                ColumnLayout {
                    spacing: 0
                    Layout.fillWidth: true
                    Txt {
                        text: String(row.modelData.name)
                        font.bold: true
                        elide: Text.ElideMiddle
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                    Txt {
                        text: row.detail
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                }
                IconButton {
                    objectName: "galleryOpen"
                    visible: row.isImage
                    glyph: "images"
                    tip: App.trArgs("gallery-open", JSON.stringify({ name: String(row.modelData.name) }), App.revision)
                    onClicked: root.imageRequested(String(row.modelData.messageId), String(row.modelData.attachmentId))
                }
                IconButton {
                    objectName: "gallerySave"
                    glyph: "download-simple"
                    tip: App.trArgs("attach-download", JSON.stringify({ name: String(row.modelData.name) }), App.revision)
                    onClicked: root.saveRequested(String(row.modelData.messageId), String(row.modelData.attachmentId))
                }
                IconButton {
                    objectName: "galleryJump"
                    glyph: "chat-circle-dots"
                    tip: App.tr("gallery-jump", App.revision)
                    onClicked: {
                        // The list empties when the dialog closes: the message is named first.
                        const id = String(row.modelData.messageId)
                        const gallery = root
                        gallery.jumpRequested(id)
                        gallery.close()
                    }
                }
            }
        }
    }
    AppButton {
        objectName: "galleryMore"
        visible: root.files.length > root.shown
        text: App.trArgs("gallery-more", JSON.stringify({ n: root.files.length - root.shown }), App.revision)
        Layout.alignment: Qt.AlignHCenter
        onClicked: root.shown += 40
    }
    Txt {
        text: App.tr("gallery-note", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
}
