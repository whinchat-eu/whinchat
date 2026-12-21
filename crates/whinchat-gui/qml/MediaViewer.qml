import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The picture viewer: one image of the conversation at full size, with zoom, pan and a way to
// the next and the previous picture. The picture is made by the decoder process (`Media.viewImage`);
// this file only shows the PNG that came back, it never decodes the original.
// `items` is [{messageId, attachmentId, name, size}] of the conversation, oldest first.
Popup {
    id: root
    property string accountId
    property string convId
    property var items: []
    property int index: 0
    // The person asked to keep the picture: the window opens the folder dialog.
    signal saveRequested(var item)

    readonly property var current: index >= 0 && index < items.length ? items[index] : null
    readonly property string key: current ? Media.fileKey(accountId, convId, String(current.messageId), String(current.attachmentId)) : ""
    readonly property var info: Util.parseObject(Media.pictureInfo(key, Media.revision)) || ({ state: "none" })
    readonly property bool ready: info.state === "ready" && info.w > 0 && info.h > 0
    readonly property real zoomMin: 0.1
    readonly property real zoomMax: 8
    // The picture shows whole (never bigger than itself), or at the zoom the person chose.
    property bool fit: true
    property real zoom: 1
    readonly property real fitScale: ready ? Math.min(1, view.width / info.w, view.height / info.h) : 1
    readonly property real factor: fit ? fitScale : zoom
    readonly property bool canPrev: index > 0
    readonly property bool canNext: index < items.length - 1
    readonly property bool overflows: ready && (info.w * factor > view.width + 1 || info.h * factor > view.height + 1)

    parent: Overlay.overlay
    anchors.centerIn: Overlay.overlay
    width: Overlay.overlay ? Overlay.overlay.width : 800
    height: Overlay.overlay ? Overlay.overlay.height : 600
    padding: 0
    modal: true
    focus: true
    closePolicy: Popup.CloseOnEscape
    Overlay.modal: Rectangle { color: Theme.scrim }
    background: Rectangle { color: Theme.canvas }

    function show(list, at) {
        items = list
        index = Math.max(0, Math.min(at, list.length - 1))
        open()
    }
    function load() {
        const item = index >= 0 && index < items.length ? items[index] : null
        if (visible && item) {
            fit = true
            Media.viewImage(accountId, convId, String(item.messageId), String(item.attachmentId))
        }
    }
    onOpened: { load(); view.forceActiveFocus() }
    onIndexChanged: load()
    function step(d) {
        const n = index + d
        if (n >= 0 && n < items.length)
            index = n
        // A button that was pressed may be disabled now (the last picture): the keys keep working.
        view.forceActiveFocus()
    }
    function clamp(v) { return Math.max(zoomMin, Math.min(zoomMax, v)) }
    // Zooms to `target`, the point (px, py) of the view stays where it is.
    function zoomTo(target, px, py) {
        if (!ready)
            return
        const old = factor
        const ox = (view.contentX + px - pic.x) / old
        const oy = (view.contentY + py - pic.y) / old
        zoom = clamp(target)
        fit = false
        view.contentX = ox * zoom + pic.x - px
        view.contentY = oy * zoom + pic.y - py
        view.returnToBounds()
    }
    function zoomBy(by) { zoomTo(factor * by, view.width / 2, view.height / 2) }
    function showFit() { fit = true; view.contentX = 0; view.contentY = 0 }
    function showActual() { zoomTo(1, view.width / 2, view.height / 2) }
    // The arrows move the picture; one that fits goes to the next and the previous picture.
    function pan(dx, dy) {
        if (overflows) {
            view.contentX = Math.max(0, Math.min(view.contentWidth - view.width, view.contentX + dx))
            view.contentY = Math.max(0, Math.min(view.contentHeight - view.height, view.contentY + dy))
        } else if (dx !== 0) {
            step(dx > 0 ? 1 : -1)
        }
    }

    contentItem: ColumnLayout {
        spacing: 0
        Keys.onPressed: event => {
            const dist = Theme.px(60)
            switch (event.key) {
            case Qt.Key_Plus: case Qt.Key_Equal: root.zoomBy(1.25); break
            case Qt.Key_Minus: root.zoomBy(1 / 1.25); break
            case Qt.Key_0: root.showFit(); break
            case Qt.Key_1: root.showActual(); break
            case Qt.Key_Left: root.pan(-dist, 0); break
            case Qt.Key_Right: root.pan(dist, 0); break
            case Qt.Key_Up: root.pan(0, -dist); break
            case Qt.Key_Down: root.pan(0, dist); break
            case Qt.Key_PageUp: root.step(-1); break
            case Qt.Key_PageDown: root.step(1); break
            case Qt.Key_Home: root.index = 0; break
            case Qt.Key_End: root.index = Math.max(0, root.items.length - 1); break
            default: return
            }
            event.accepted = true
        }
        Rectangle {
            Layout.fillWidth: true
            implicitHeight: bar.implicitHeight + 2 * Theme.s2
            color: Theme.panel
            RowLayout {
                id: bar
                anchors.fill: parent
                anchors.margins: Theme.s2
                spacing: Theme.s2
                Txt {
                    text: root.current ? String(root.current.name) : ""
                    font.bold: true
                    elide: Text.ElideMiddle
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                    Accessible.role: Accessible.Heading
                }
                Txt {
                    id: counter
                    visible: root.items.length > 1
                    text: App.trArgs("viewer-position", JSON.stringify({ n: root.index + 1, total: root.items.length }), App.revision)
                    color: Theme.muted
                    wrapMode: Text.NoWrap
                }
                IconButton {
                    objectName: "viewerPrev"
                    glyph: "caret-left"
                    enabled: root.canPrev
                    tip: App.tr("viewer-previous", App.revision)
                    onClicked: root.step(-1)
                }
                IconButton {
                    objectName: "viewerNext"
                    glyph: "caret-right"
                    enabled: root.canNext
                    tip: App.tr("viewer-next", App.revision)
                    onClicked: root.step(1)
                }
                AppButton {
                    objectName: "viewerZoomOut"
                    text: "−"
                    enabled: root.ready && root.factor > root.zoomMin
                    Accessible.name: App.tr("viewer-zoom-out", App.revision)
                    onClicked: root.zoomBy(1 / 1.25)
                }
                Txt {
                    objectName: "viewerZoomText"
                    text: Math.round(root.factor * 100) + " %"
                    color: Theme.muted
                    wrapMode: Text.NoWrap
                    horizontalAlignment: Text.AlignHCenter
                    Layout.minimumWidth: Theme.px(52)
                    Accessible.role: Accessible.StaticText
                    Accessible.name: App.trArgs("viewer-zoom-level", JSON.stringify({ percent: Math.round(root.factor * 100) }), App.revision)
                }
                AppButton {
                    objectName: "viewerZoomIn"
                    text: "+"
                    enabled: root.ready && root.factor < root.zoomMax
                    Accessible.name: App.tr("viewer-zoom-in", App.revision)
                    onClicked: root.zoomBy(1.25)
                }
                AppButton {
                    objectName: "viewerFit"
                    text: App.tr("viewer-fit", App.revision)
                    enabled: root.ready && !root.fit
                    onClicked: root.showFit()
                }
                AppButton {
                    objectName: "viewerActual"
                    text: "100 %"
                    enabled: root.ready && (root.fit || root.zoom !== 1)
                    onClicked: root.showActual()
                }
                AppButton {
                    objectName: "viewerSave"
                    glyph: "download-simple"
                    text: App.tr("viewer-save", App.revision)
                    enabled: root.current !== null
                    onClicked: root.saveRequested(root.current)
                }
                IconButton {
                    objectName: "viewerClose"
                    glyph: "x"
                    tip: App.tr("viewer-close", App.revision)
                    onClicked: root.close()
                }
            }
        }
        Item {
            Layout.fillWidth: true
            Layout.fillHeight: true
            Flickable {
            id: view
            objectName: "viewerView"
            anchors.fill: parent
            clip: true
            contentWidth: Math.max(width, pic.width)
            contentHeight: Math.max(height, pic.height)
            boundsBehavior: Flickable.StopAtBounds
            interactive: root.overflows
            ScrollBar.vertical: AppScrollBar {}
            ScrollBar.horizontal: AppScrollBar {}
            Accessible.role: Accessible.Pane
            Accessible.name: root.current ? App.trArgs("viewer-image", JSON.stringify({ name: String(root.current.name) }), App.revision) : ""

            Image {
                id: pic
                objectName: "viewerPicture"
                visible: root.ready
                x: Math.max(0, (view.width - width) / 2)
                y: Math.max(0, (view.height - height) / 2)
                width: root.ready ? root.info.w * root.factor : 0
                height: root.ready ? root.info.h * root.factor : 0
                source: root.ready ? Media.pictureUrl(root.key, Media.revision) : ""
                cache: false
                smooth: true
                mipmap: true
                fillMode: Image.Stretch
                Accessible.role: Accessible.Graphic
                Accessible.name: root.current ? String(root.current.name) : ""
            }
            PinchHandler {
                id: pinch
                target: null
                property real start: 1
                onActiveChanged: if (active) start = root.factor
                onActiveScaleChanged: if (active) root.zoomTo(start * activeScale, centroid.position.x, centroid.position.y)
            }
            Txt {
                id: status
                objectName: "viewerStatus"
                anchors.centerIn: parent
                width: Math.min(parent.width - 2 * Theme.s5, Theme.px(480))
                horizontalAlignment: Text.AlignHCenter
                visible: !root.ready
                color: root.info.state === "failed" ? Theme.danger : Theme.muted
                text: root.info.state === "failed" ? App.trArgs("viewer-failed", JSON.stringify({ reason: root.info.reason || "" }), App.revision)
                    : App.tr("viewer-loading", App.revision)
                Accessible.role: Accessible.StaticText
                Accessible.name: text
            }
            }
            // The wheel zooms (with or without Ctrl); it passes clicks and drags on.
            MouseArea {
                anchors.fill: parent
                acceptedButtons: Qt.NoButton
                onWheel: wheel => {
                    const by = wheel.angleDelta.y > 0 ? 1.15 : 1 / 1.15
                    root.zoomTo(root.factor * by, wheel.x, wheel.y)
                }
            }
        }
    }
}
