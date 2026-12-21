import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The preview of one link of a message, on click only. Until the click it is one line: the
// host that the click will contact and a "Preview" button. Nothing is fetched, and the other
// server learns nothing, before the click. The click is the consent for this one link.
// The page is fetched by the interface and read by the sandboxed decoder process
// (docs/link-previews.md); what comes back is plain text and a small picture.
Rectangle {
    id: root
    property string url
    property color fg: Theme.text
    property color fgMuted: Theme.muted
    property color panelColor: Theme.hover

    readonly property var st: Util.parseObject(LinkPreviews.stateJson(url, LinkPreviews.revision))
    readonly property string phase: st.state !== undefined ? st.state : "none"
    readonly property string host: st.host !== undefined ? st.host : ""
    readonly property bool available: phase !== "off" && phase !== "none" && host !== ""

    visible: available
    implicitWidth: Theme.px(280)
    implicitHeight: available ? content.implicitHeight + 2 * Theme.s2 : 0
    radius: Theme.radiusM
    color: panelColor
    clip: true
    Accessible.role: Accessible.Grouping
    Accessible.name: App.trArgs("link-preview-from", JSON.stringify({ host: host }), App.revision)

    ColumnLayout {
        id: content
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.margins: Theme.s2
        spacing: Theme.s2

        // Before the click, while it loads, and after a failure.
        RowLayout {
            visible: root.phase !== "done"
            spacing: Theme.s2
            Layout.fillWidth: true
            Icon {
                name: "link"
                color: root.fgMuted
                Layout.alignment: Qt.AlignVCenter
            }
            ColumnLayout {
                spacing: 0
                Layout.fillWidth: true
                Txt {
                    objectName: "previewHost"
                    text: root.phase === "loading" ? App.trArgs("link-preview-loading", JSON.stringify({ host: root.host }), App.revision)
                        : root.phase === "failed" ? App.tr("preview-error-" + root.st.error, App.revision)
                        : root.host
                    color: root.fg
                    font.bold: true
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                Txt {
                    visible: root.phase === "idle" || root.phase === "failed"
                    text: App.tr("link-preview-hint", App.revision)
                    color: root.fgMuted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
            }
            AppButton {
                id: previewButton
                objectName: "previewButton"
                visible: root.phase === "idle" || root.phase === "failed"
                text: root.phase === "failed" ? App.tr("link-preview-retry", App.revision) : App.tr("link-preview-button", App.revision)
                Accessible.name: App.trArgs("link-preview-button-named", JSON.stringify({ host: root.host }), App.revision)
                ToolTip.text: App.trArgs("link-preview-tip", JSON.stringify({ host: root.host }), App.revision)
                ToolTip.visible: hovered || visualFocus
                ToolTip.delay: 300
                onClicked: LinkPreviews.request(root.url)
            }
        }

        // The result: a small picture, the title, the description, where it is from.
        RowLayout {
            visible: root.phase === "done"
            spacing: Theme.s2
            Layout.fillWidth: true
            Image {
                id: picture
                visible: root.phase === "done" && root.st.image !== undefined && root.st.image !== null
                source: visible ? root.st.image : ""
                Layout.preferredWidth: Theme.px(72)
                Layout.preferredHeight: Theme.px(72)
                Layout.alignment: Qt.AlignTop
                fillMode: Image.PreserveAspectCrop
                cache: false
                Accessible.ignored: true
            }
            ColumnLayout {
                spacing: Theme.s1
                Layout.fillWidth: true
                Txt {
                    visible: text !== ""
                    text: root.st.title ? root.st.title : ""
                    color: root.fg
                    font.bold: true
                    maximumLineCount: 2
                    elide: Text.ElideRight
                    Layout.fillWidth: true
                }
                Txt {
                    visible: text !== ""
                    text: root.st.description ? root.st.description : ""
                    color: root.fgMuted
                    font.pixelSize: Theme.fontSmall
                    maximumLineCount: 3
                    elide: Text.ElideRight
                    Layout.fillWidth: true
                }
                Txt {
                    text: (root.st.site ? root.st.site + " \u00b7 " : "") + (root.st.pageHost ? root.st.pageHost : root.host)
                    color: root.fgMuted
                    font.pixelSize: Theme.fontSmall
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
            }
            IconButton {
                objectName: "previewClose"
                glyph: "x"
                tip: App.tr("link-preview-close", App.revision)
                Layout.alignment: Qt.AlignTop
                onClicked: LinkPreviews.dismiss(root.url)
            }
        }
    }
}
