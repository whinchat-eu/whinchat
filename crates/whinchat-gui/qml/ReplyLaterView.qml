import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The conversations marked "reply later", the ones that are due first. Open goes to the
// conversation (at the message when one was marked), Snooze moves the reminder, Done removes the
// mark. A mark also goes when the person sends a message in that conversation.
AppDialog {
    id: root
    readonly property var items: Util.parse(Quick.laterJson)
    readonly property alias list: view
    signal openRequested(string accountId, string convId, string messageId)
    signal snoozeRequested(string accountId, string convId, string title)

    title: App.tr("later-view-title", App.revision)
    preferredWidth: Theme.px(620)

    function dueText(it) {
        if (it.dueMs <= 0)
            return App.tr("later-no-reminder-row", App.revision)
        return App.trArgs(it.due ? "later-due-since" : "later-due-at",
            JSON.stringify({ time: Qt.formatDateTime(new Date(it.dueMs), Locale.ShortFormat) }), App.revision)
    }

    Txt {
        text: App.tr("later-view-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        visible: root.items.length === 0
        text: App.tr("later-empty", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
        Layout.topMargin: Theme.s3
    }
    ListView {
        id: view
        visible: root.items.length > 0
        Layout.fillWidth: true
        Layout.preferredHeight: Math.min(contentHeight, Theme.px(380))
        clip: true
        spacing: Theme.s2
        model: root.items
        boundsBehavior: Flickable.StopAtBounds
        ScrollBar.vertical: AppScrollBar {}
        Accessible.role: Accessible.List
        Accessible.name: App.tr("later-view-title", App.revision)
        delegate: Rectangle {
            id: row
            required property var modelData
            width: ListView.view.width
            height: col.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.width: modelData.due ? 2 : 1
            border.color: modelData.due ? Theme.accent : Theme.line
            Accessible.role: Accessible.ListItem
            Accessible.name: modelData.title + ", " + modelData.accountName + ", " + root.dueText(modelData)
            ColumnLayout {
                id: col
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s2
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    AccountDot {
                        accountColor: row.modelData.accountColor
                        abbr: row.modelData.accountAbbr
                        label: row.modelData.accountName
                        size: Theme.px(22)
                        showAbbr: true
                        tip: false
                    }
                    Txt {
                        text: row.modelData.title !== "" ? row.modelData.title : row.modelData.convId
                        font.bold: true
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                }
                Txt {
                    text: root.dueText(row.modelData)
                    color: row.modelData.due ? Theme.accent : Theme.muted
                    font.bold: row.modelData.due
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                Flow {
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    AppButton {
                        text: App.tr("later-open", App.revision)
                        kind: "primary"
                        onClicked: {
                            root.close()
                            root.openRequested(row.modelData.accountId, row.modelData.convId, row.modelData.message)
                        }
                    }
                    AppButton {
                        text: App.tr("later-snooze", App.revision)
                        onClicked: root.snoozeRequested(row.modelData.accountId, row.modelData.convId, row.modelData.title)
                    }
                    AppButton {
                        text: App.tr("later-done", App.revision)
                        glyph: "check"
                        onClicked: Quick.laterDone(row.modelData.accountId, row.modelData.convId)
                    }
                }
            }
        }
    }
}
