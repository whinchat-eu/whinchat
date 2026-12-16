import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Header, history and composer of the selected conversation.
Rectangle {
    id: root
    property bool narrow: false
    signal backRequested

    readonly property bool hasConversation: App.currentConversation !== ""
    readonly property var items: prepare(Util.parse(App.messagesJson))

    // Adds the flags the delegate needs: day change and sender change.
    function prepare(list) {
        return list.map((m, i) => {
            const prev = i > 0 ? list[i - 1] : null
            return Object.assign({}, m, {
                showDay: m.sentAtMs > 0 && (!prev || !Util.sameDay(prev.sentAtMs, m.sentAtMs)),
                showSender: !m.fromMe && (!prev || prev.fromMe || prev.sender !== m.sender
                    || !Util.sameDay(prev.sentAtMs, m.sentAtMs))
            })
        })
    }

    function focusInput() {
        composer.focusInput()
    }

    color: Theme.canvas
    onHasConversationChanged: if (hasConversation && !narrow) focusInput()
    onItemsChanged: Util.sync(rows, items)
    Component.onCompleted: Util.sync(rows, items)

    ListModel {
        id: rows
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        Rectangle {
            Layout.fillWidth: true
            implicitHeight: 64
            color: Theme.panel
            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: Theme.s3
                anchors.rightMargin: Theme.s4
                spacing: Theme.s2
                IconButton {
                    visible: root.narrow
                    glyph: "caret-left"
                    tip: App.tr("messages-back", App.revision)
                    onClicked: root.backRequested()
                }
                Txt {
                    visible: root.hasConversation
                    text: App.currentTitle
                    font.bold: true
                    font.pixelSize: Theme.fontLarge
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                    Layout.leftMargin: root.narrow ? 0 : Theme.s2
                    Accessible.role: Accessible.Heading
                }
                Item {
                    visible: !root.hasConversation
                    Layout.fillWidth: true
                }
                BusyIndicator {
                    running: App.busy
                    visible: App.busy
                    implicitWidth: 24
                    implicitHeight: 24
                    palette.dark: Theme.accent
                    Accessible.name: App.tr("busy-label", App.revision)
                }
            }
            Rectangle {
                anchors.bottom: parent.bottom
                width: parent.width
                height: 1
                color: Theme.line
            }
        }
        ConnectionBanner {
            Layout.fillWidth: true
        }
        Item {
            Layout.fillWidth: true
            Layout.fillHeight: true

            ListView {
                id: list
                property bool follow: true

                anchors.fill: parent
                visible: root.hasConversation && root.items.length > 0
                clip: true
                model: rows
                spacing: 3
                topMargin: Theme.s3
                bottomMargin: Theme.s3
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: AppScrollBar {}
                Accessible.role: Accessible.List
                Accessible.name: App.currentTitle

                // Stick to the newest message unless the user scrolled up.
                onContentYChanged: follow = atYEnd
                onContentHeightChanged: if (follow) Qt.callLater(toEnd)
                onHeightChanged: if (follow) Qt.callLater(toEnd)
                onCountChanged: if (follow) Qt.callLater(toEnd)
                // positionViewAtEnd stops short of bottomMargin, where atYEnd (and so follow) is still false.
                function toEnd() {
                    positionViewAtEnd()
                    contentY = Math.max(originY - topMargin, originY + contentHeight + bottomMargin - height)
                }
                Connections {
                    target: App
                    function onCurrentConversationChanged() {
                        list.follow = true
                        Qt.callLater(list.toEnd)
                    }
                }
                delegate: MessageBubble {
                    required property var modelData
                    width: ListView.view.width
                    m: modelData
                }
            }
            EmptyState {
                anchors.centerIn: parent
                width: Math.min(parent.width - 2 * Theme.s5, 360)
                visible: !list.visible
                bird: !root.hasConversation
                glyph: "chat-circle-dots"
                title: App.tr(root.hasConversation ? "messages-empty" : "messages-select", App.revision)
                hint: App.tr(root.hasConversation ? "messages-empty-hint" : "messages-select-hint", App.revision)
            }
        }
        Composer {
            id: composer
            Layout.fillWidth: true
            visible: root.hasConversation
            active: root.hasConversation
        }
    }
}
