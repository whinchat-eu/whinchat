import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The messages that mention the person, from all accounts, grouped by conversation, newest
// first. A row jumps to the message in its conversation; "Mark as seen" clears the dots of a
// conversation, "Mark all as seen" of everything. The service says who is mentioned; nothing is
// guessed from the text. Conversations that are muted or held back by a focus profile are listed
// but do not count in the badge of the rail.
AppDialog {
    id: root
    readonly property var groups: Util.parse(Convo.mentionsJson)
    readonly property alias list: view
    signal openRequested(string accountId, string convId, string messageId)

    title: App.tr("mentions-title", App.revision)
    preferredWidth: Theme.px(660)

    function show() {
        Convo.mentionsOpen()
        open()
    }
    onClosed: Convo.mentionsClose()

    function timeText(ms) {
        return ms > 0 ? Util.dateTime(ms) : ""
    }

    Txt {
        text: App.tr("mentions-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    RowLayout {
        visible: root.groups.length > 0
        Layout.fillWidth: true
        Item { Layout.fillWidth: true }
        AppButton {
            objectName: "markAllSeen"
            text: App.tr("mentions-seen-all", App.revision)
            glyph: "checks"
            enabled: Convo.mentionsCount > 0 || root.groups.some(g => g.unseen > 0)
            onClicked: Convo.mentionsSeen("", "")
        }
    }
    Txt {
        visible: root.groups.length === 0
        text: App.tr("mentions-empty", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
        Layout.topMargin: Theme.s3
    }
    ListView {
        id: view
        visible: root.groups.length > 0
        Layout.fillWidth: true
        Layout.preferredHeight: Math.min(contentHeight, Theme.px(420))
        clip: true
        spacing: Theme.s3
        model: root.groups
        boundsBehavior: Flickable.StopAtBounds
        ScrollBar.vertical: AppScrollBar {}
        Accessible.role: Accessible.List
        Accessible.name: App.tr("mentions-title", App.revision)
        delegate: Rectangle {
            id: group
            required property var modelData
            width: ListView.view.width
            height: col.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.width: 1
            border.color: modelData.unseen > 0 ? Theme.accent : Theme.line
            Accessible.role: Accessible.Grouping
            Accessible.name: modelData.title + ", " + modelData.accountName
            ColumnLayout {
                id: col
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s2
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    AccountDot {
                        accountColor: group.modelData.accountColor
                        abbr: group.modelData.accountAbbr
                        label: group.modelData.accountName
                        size: Theme.px(22)
                        showAbbr: true
                        tip: false
                    }
                    Txt {
                        text: group.modelData.title !== "" ? group.modelData.title : group.modelData.convId
                        font.bold: true
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                    Txt {
                        visible: group.modelData.quiet
                        text: App.tr("mentions-quiet", App.revision)
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                    }
                    AppButton {
                        objectName: "markSeen"
                        visible: group.modelData.unseen > 0
                        text: App.tr("mentions-seen", App.revision)
                        glyph: "check"
                        Accessible.name: App.trArgs("mentions-seen-in", JSON.stringify({ title: group.modelData.title }), App.revision)
                        onClicked: Convo.mentionsSeen(group.modelData.accountId, group.modelData.convId)
                    }
                }
                Repeater {
                    model: group.modelData.items
                    delegate: Rectangle {
                        id: item
                        objectName: "mentionRow"
                        required property var modelData
                        Layout.fillWidth: true
                        implicitHeight: line.implicitHeight + 2 * Theme.s2
                        radius: Theme.radiusS
                        color: itemArea.containsMouse || activeFocus ? Theme.hover : "transparent"
                        border.width: activeFocus ? 2 : 0
                        border.color: Theme.focus
                        activeFocusOnTab: true
                        Accessible.role: Accessible.Button
                        Accessible.name: modelData.sender + ": " + modelData.snippet
                        Accessible.onPressAction: itemArea.clicked(null)
                        Keys.onReturnPressed: itemArea.clicked(null)
                        Keys.onEnterPressed: itemArea.clicked(null)
                        Keys.onSpacePressed: itemArea.clicked(null)
                        ColumnLayout {
                            id: line
                            anchors.fill: parent
                            anchors.margins: Theme.s2
                            spacing: 0
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: Theme.s2
                                Rectangle {
                                    visible: item.modelData.unseen
                                    width: Theme.px(8)
                                    height: width
                                    radius: width / 2
                                    color: Theme.accent
                                    Accessible.ignored: true
                                }
                                Txt {
                                    text: item.modelData.sender
                                    font.bold: item.modelData.unseen
                                    elide: Text.ElideRight
                                    wrapMode: Text.NoWrap
                                    Layout.fillWidth: true
                                }
                                Txt {
                                    text: root.timeText(item.modelData.sentAtMs)
                                    color: Theme.muted
                                    font.pixelSize: Theme.fontSmall
                                    wrapMode: Text.NoWrap
                                }
                            }
                            Txt {
                                text: item.modelData.snippet
                                color: Theme.muted
                                elide: Text.ElideRight
                                maximumLineCount: 2
                                Layout.fillWidth: true
                            }
                        }
                        MouseArea {
                            id: itemArea
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                // Marking seen changes the list and so destroys this row: take the
                                // values first and mark last.
                                const account = group.modelData.accountId
                                const conv = group.modelData.convId
                                const dialog = root
                                dialog.close()
                                dialog.openRequested(account, conv, item.modelData.messageId)
                                Convo.mentionsSeen(account, conv)
                            }
                        }
                    }
                }
            }
        }
    }
}
