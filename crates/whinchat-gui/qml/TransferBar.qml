import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The files of a conversation that go out or come in: name, progress and a cancel button
// while they run; the reason and a dismiss button when one failed. Finished transfers
// show in their message instead. `transfers` is an array of `Messaging.transfersJson`.
Column {
    id: root
    property var transfers: []
    readonly property var shown: transfers.filter(t => t.state === "running" || t.state === "failed")

    visible: shown.length > 0
    width: parent ? parent.width : 0

    Repeater {
        model: root.shown
        delegate: Rectangle {
            id: row
            required property var modelData
            readonly property bool failed: modelData.state === "failed"
            readonly property bool known: modelData.total > 0
            width: root.width
            implicitHeight: line.implicitHeight + 2 * Theme.s2
            height: implicitHeight
            color: failed ? Theme.dangerBg : Theme.panel
            Accessible.role: failed ? Accessible.AlertMessage : Accessible.ProgressBar
            Accessible.name: failed ? App.trArgs("transfer-failed", JSON.stringify({ name: modelData.name, reason: modelData.error }), App.revision)
                : App.trArgs(modelData.direction === "up" ? "transfer-sending" : "transfer-receiving",
                             JSON.stringify({ name: modelData.name }), App.revision)
                  + (known ? ", " + Math.round(100 * modelData.done / modelData.total) + " %" : "")
            Rectangle {
                width: parent.width
                height: 1
                color: Theme.line
            }
            RowLayout {
                id: line
                anchors.fill: parent
                anchors.leftMargin: Theme.s3
                anchors.rightMargin: Theme.s2
                spacing: Theme.s2
                Icon {
                    name: row.failed ? "warning-circle" : modelData.direction === "up" ? "paperclip" : "download-simple"
                    color: row.failed ? Theme.danger : Theme.muted
                    size: Theme.px(18)
                }
                ColumnLayout {
                    spacing: 2
                    Layout.fillWidth: true
                    Txt {
                        text: row.failed ? App.trArgs("transfer-failed", JSON.stringify({ name: row.modelData.name, reason: row.modelData.error }), App.revision)
                            : App.trArgs(row.modelData.direction === "up" ? "transfer-sending" : "transfer-receiving",
                                         JSON.stringify({ name: row.modelData.name }), App.revision)
                        color: row.failed ? Theme.danger : Theme.text
                        font.pixelSize: Theme.fontSmall
                        elide: Text.ElideMiddle
                        wrapMode: row.failed ? Text.Wrap : Text.NoWrap
                        Layout.fillWidth: true
                    }
                    ProgressBar {
                        visible: !row.failed
                        from: 0
                        to: row.known ? row.modelData.total : 1
                        value: row.known ? row.modelData.done : 0
                        Layout.fillWidth: true
                        Layout.preferredHeight: Theme.px(6)
                        Accessible.ignored: true
                        background: Rectangle { radius: 3; color: Theme.line }
                        contentItem: Item {
                            Rectangle {
                                width: parent.width * (row.known ? parent.parent.visualPosition : 0.3)
                                height: parent.height
                                radius: 3
                                color: Theme.accent
                            }
                        }
                    }
                }
                IconButton {
                    glyph: "x"
                    tip: App.tr(row.failed ? "transfer-dismiss" : "transfer-cancel", App.revision)
                    onClicked: row.failed ? Messaging.dismissTransfer(row.modelData.id) : Messaging.cancelTransfer(row.modelData.id)
                }
            }
        }
    }
}
