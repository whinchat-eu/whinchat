import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// A bar under the header of a conversation that is marked "reply later": says so (and when the
// reminder is or was), and has Done and Snooze. It is only shown for a mark; the mark goes when a
// message is sent here or with Done. Nothing is sent to the account's service.
Rectangle {
    id: root
    property string accountId: ""
    property string convId: ""
    property string title: ""
    readonly property var mark: Util.parseObject(Quick.revision >= 0 && accountId !== "" ? Quick.laterOf(accountId, convId) : "")
    readonly property bool marked: mark !== null
    signal snoozeRequested(string accountId, string convId, string title)

    visible: marked
    implicitHeight: visible ? row.implicitHeight + 2 * Theme.s2 : 0
    color: mark && mark.due ? Theme.hover : Theme.panel
    Accessible.role: Accessible.StaticText
    Accessible.name: text.text
    RowLayout {
        id: row
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.verticalCenter: parent.verticalCenter
        anchors.leftMargin: Theme.s4
        anchors.rightMargin: Theme.s3
        spacing: Theme.s2
        Icon {
            name: "clock"
            size: Theme.px(18)
            color: root.mark && root.mark.due ? Theme.accent : Theme.muted
        }
        Txt {
            id: text
            text: !root.mark ? "" : root.mark.dueMs <= 0 ? App.tr("later-bar-marked", App.revision)
                : App.trArgs(root.mark.due ? "later-bar-due" : "later-bar-at",
                    JSON.stringify({ time: Qt.formatDateTime(new Date(root.mark.dueMs), Locale.ShortFormat) }), App.revision)
            font.pixelSize: Theme.fontSmall
            font.bold: root.mark ? root.mark.due : false
            elide: Text.ElideRight
            wrapMode: Text.NoWrap
            Layout.fillWidth: true
        }
        AppButton {
            text: App.tr("later-snooze", App.revision)
            kind: "ghost"
            onClicked: root.snoozeRequested(root.accountId, root.convId, root.title)
        }
        AppButton {
            text: App.tr("later-done", App.revision)
            kind: "ghost"
            glyph: "check"
            onClicked: Quick.laterDone(root.accountId, root.convId)
        }
    }
    Rectangle {
        anchors.bottom: parent.bottom
        width: parent.width
        height: 1
        color: Theme.line
    }
}
