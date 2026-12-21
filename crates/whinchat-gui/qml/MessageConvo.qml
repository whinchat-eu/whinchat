import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// What a message adds in a conversation: the thread chip of a root ("3 replies", opens the
// thread) and of an answer ("In a thread"). `convo` is the object of the `convoJson` role.
Column {
    id: root
    property var convo: null
    property bool canThread: false
    property color fg: Theme.text
    property color panelColor: Theme.hover
    readonly property int replies: convo && convo.replies ? convo.replies : 0
    readonly property bool inThread: convo !== null && convo.threadRoot !== undefined
    signal threadRequested

    spacing: Theme.s1
    visible: canThread && (replies > 0 || inThread)

    Button {
        id: chip
        objectName: "threadChip"
        visible: root.visible
        focusPolicy: Qt.StrongFocus
        hoverEnabled: true
        implicitHeight: Theme.touchMin
        implicitWidth: chipRow.implicitWidth + 2 * Theme.s2
        onClicked: root.threadRequested()
        Keys.onReturnPressed: clicked()
        Accessible.role: Accessible.Button
        Accessible.name: label.text
        background: Rectangle {
            radius: height / 2
            color: root.panelColor
            border.width: chip.visualFocus ? 3 : 1
            border.color: chip.visualFocus ? Theme.focus : Theme.line
        }
        contentItem: Row {
            id: chipRow
            spacing: Theme.s1
            Icon {
                name: "chats"
                size: Theme.px(14)
                color: root.fg
                anchors.verticalCenter: parent.verticalCenter
            }
            Txt {
                id: label
                text: root.replies > 0
                    ? App.trArgs("thread-replies", JSON.stringify({ n: root.replies }), App.revision)
                    : App.tr("thread-in", App.revision)
                color: root.fg
                font.pixelSize: Theme.fontSmall
                wrapMode: Text.NoWrap
                anchors.verticalCenter: parent.verticalCenter
            }
        }
    }
}
