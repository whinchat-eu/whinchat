import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQml.Models
import eu.whinchat.app

// Header, history and composer of the selected conversation.
Rectangle {
    id: root
    property bool narrow: false
    signal backRequested
    signal securityRequested(string accountId, string convId, string subject)

    readonly property bool hasConversation: App.currentKey !== ""
    // Counted from the model's own signals: ListView.count does not announce a change that
    // evens out within one event (all rows removed, the new ones inserted).
    property int rows: 0

    Component.onCompleted: rows = MessagesModel.rowCount()
    Connections {
        target: MessagesModel
        function onRowsInserted() { root.rows = MessagesModel.rowCount() }
        function onRowsRemoved() { root.rows = MessagesModel.rowCount() }
        function onModelReset() { root.rows = MessagesModel.rowCount() }
    }

    function focusInput() {
        composer.focusInput()
    }
    // The row above `i`, for the day separator and the sender name.
    function previous(i) {
        return i > 0 && i <= lookup.items.count ? lookup.items.get(i - 1).model : null
    }

    color: Theme.canvas
    onHasConversationChanged: if (hasConversation && !narrow) focusInput()

    // Reads rows of MessagesModel by index; the view itself uses the model directly.
    DelegateModel {
        id: lookup
        model: MessagesModel
        delegate: Item {}
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        Rectangle {
            Layout.fillWidth: true
            implicitHeight: 68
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
                ColumnLayout {
                    visible: root.hasConversation
                    spacing: 0
                    Layout.fillWidth: true
                    Layout.leftMargin: root.narrow ? 0 : Theme.s2
                    Txt {
                        text: App.currentTitle
                        font.bold: true
                        font.pixelSize: Theme.fontLarge
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                        Accessible.role: Accessible.Heading
                    }
                    RowLayout {
                        spacing: Theme.s2
                        Layout.fillWidth: true
                        AccountDot {
                            accountColor: App.currentAccountColor
                            abbr: App.currentAccountAbbr
                            label: App.currentAccountName
                            size: 12
                        }
                        Txt {
                            text: App.currentAccountName + (App.currentAccountState !== "connected"
                                ? " · " + App.tr("account-state-" + App.currentAccountState, App.revision) : "")
                            color: Theme.muted
                            font.pixelSize: Theme.fontSmall
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                        }
                    }
                }
                SecurityIcon {
                    visible: root.hasConversation
                    level: App.currentLevel
                    showLabel: !root.narrow
                    onClicked: root.securityRequested(App.currentAccountId, App.currentConvId, App.currentTitle)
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
                visible: root.hasConversation && root.rows > 0
                clip: true
                model: MessagesModel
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
                    function onCurrentKeyChanged() {
                        list.follow = true
                        Qt.callLater(list.toEnd)
                    }
                }
                delegate: MessageBubble {
                    required property int index
                    width: ListView.view.width
                    prev: root.previous(index)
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
