import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The thread of a message in a side panel: the root, the answers shown so far, and a composer
// of its own. It shows while `Convo.threadJson` is not empty; closing it clears that.
Rectangle {
    id: root
    // The core holds one thread. It shows in the window that shows its conversation: `owns` (a
    // function of the thread's JSON object, or null for any) says whether this panel is that one.
    property var owns: null
    readonly property var thread: {
        const t = Util.parseObject(Convo.threadJson)
        return t !== null && (owns === null || owns(t)) ? t : null
    }
    readonly property bool open: thread !== null
    readonly property var entries: thread ? (thread.root ? [thread.root] : []).concat(thread.replies || []) : []
    signal closeRequested

    visible: open
    color: Theme.panel
    Accessible.role: Accessible.Pane
    Accessible.name: App.tr("thread-title", App.revision)

    function send() {
        const text = field.text.trim()
        if (text === "" || !thread)
            return
        Convo.sendInThread(thread.accountId, thread.convId, thread.rootId, text, "[]")
        field.clear()
    }
    // The panic lock: the answer typed here is not kept anywhere, so it goes with the lock.
    Connections {
        target: Privacy
        function onLockedChanged() {
            if (Privacy.locked)
                field.clear()
        }
    }

    Rectangle {
        anchors.left: parent.left
        width: 1
        height: parent.height
        color: Theme.line
    }
    ColumnLayout {
        anchors.fill: parent
        spacing: 0
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.s3
            Txt {
                text: App.tr("thread-title", App.revision)
                font.bold: true
                font.pixelSize: Theme.fontLarge
                Layout.fillWidth: true
                Accessible.role: Accessible.Heading
            }
            IconButton {
                objectName: "threadClose"
                glyph: "x"
                tip: App.tr("thread-close", App.revision)
                onClicked: root.closeRequested()
            }
        }
        Txt {
            visible: root.thread && !root.thread.root
            text: App.tr("thread-root-missing", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
            Layout.leftMargin: Theme.s3
            Layout.rightMargin: Theme.s3
        }
        ListView {
            id: list
            objectName: "threadList"
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            spacing: Theme.s2
            model: root.entries
            boundsBehavior: Flickable.StopAtBounds
            ScrollBar.vertical: AppScrollBar {}
            Accessible.role: Accessible.List
            Accessible.name: App.tr("thread-title", App.revision)
            onCountChanged: Qt.callLater(positionViewAtEnd)
            delegate: Rectangle {
                id: entry
                required property var modelData
                required property int index
                readonly property bool isRoot: index === 0 && root.thread && root.thread.root !== null
                width: ListView.view.width - 2 * Theme.s3
                x: Theme.s3
                implicitHeight: col.implicitHeight + 2 * Theme.s2
                height: implicitHeight
                radius: Theme.radiusM
                color: isRoot ? Theme.card : "transparent"
                border.width: isRoot ? 1 : 0
                border.color: Theme.line
                Accessible.role: Accessible.StaticText
                Accessible.name: (modelData.fromMe ? App.tr("message-from-me", App.revision) : modelData.sender)
                    + ", " + Util.clockTime(modelData.sentAtMs) + ": " + (modelData.deleted ? App.tr("message-deleted", App.revision) : modelData.text)
                Column {
                    id: col
                    x: Theme.s2
                    y: Theme.s2
                    width: parent.width - 2 * Theme.s2
                    spacing: 2
                    Row {
                        spacing: Theme.s2
                        Txt {
                            text: entry.modelData.fromMe ? App.tr("message-from-me", App.revision) : entry.modelData.sender
                            font.bold: true
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.NoWrap
                        }
                        Txt {
                            text: Util.clockTime(entry.modelData.sentAtMs)
                                + (entry.modelData.pending ? " · " + App.tr("message-pending", App.revision) : "")
                                + (entry.modelData.failed ? " · " + App.tr("message-failed", App.revision) : "")
                            color: entry.modelData.failed ? Theme.danger : Theme.muted
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.NoWrap
                        }
                    }
                    Txt {
                        width: parent.width
                        text: entry.modelData.deleted ? App.tr("message-deleted", App.revision) : entry.modelData.text
                        font.italic: entry.modelData.deleted
                        color: entry.modelData.deleted ? Theme.muted : Theme.text
                    }
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.s3
            spacing: Theme.s2
            InputField {
                id: field
                objectName: "threadInput"
                Layout.fillWidth: true
                placeholderText: App.tr("thread-placeholder", App.revision)
                Accessible.name: App.tr("thread-placeholder", App.revision)
                onAccepted: root.send()
            }
            IconButton {
                objectName: "threadSend"
                glyph: "paper-plane-right"
                tip: App.tr("thread-send", App.revision)
                enabled: field.text.trim() !== ""
                onClicked: root.send()
            }
        }
    }
}
