import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Modal dialog frame: title, close button and a scrolling body. Children go into the body.
Popup {
    id: root
    property string title
    property int preferredWidth: Theme.dialogWidth
    property bool showClose: true
    default property alias content: body.data

    modal: true
    focus: true
    anchors.centerIn: Overlay.overlay
    width: Math.min(preferredWidth, (Overlay.overlay ? Overlay.overlay.width : 800) - 2 * Theme.s4)
    height: Math.min(implicitHeight, (Overlay.overlay ? Overlay.overlay.height : 600) - 2 * Theme.s4)
    padding: Theme.s5
    closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutside

    Overlay.modal: Rectangle { color: Theme.scrim }
    background: Rectangle {
        radius: Theme.radiusL
        color: Theme.panel
        border.color: Theme.line
    }
    contentItem: ColumnLayout {
        spacing: Theme.s4
        RowLayout {
            Layout.fillWidth: true
            Txt {
                text: root.title
                font.bold: true
                font.pixelSize: Theme.fontLarge
                Layout.fillWidth: true
                Accessible.role: Accessible.Heading
            }
            IconButton {
                visible: root.showClose
                glyph: "x"
                tip: App.tr("dialog-close", App.revision)
                onClicked: root.close()
            }
        }
        ScrollView {
            id: scroll
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.preferredHeight: body.implicitHeight
            contentWidth: availableWidth
            clip: true
            ScrollBar.vertical: AppScrollBar {}
            ColumnLayout {
                id: body
                width: scroll.availableWidth
                spacing: Theme.s3
            }
        }
    }
}
