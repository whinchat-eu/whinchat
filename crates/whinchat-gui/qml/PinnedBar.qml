import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The pinned messages of a conversation, one line above the history. A click on the line jumps
// to the shown pin and moves on to the next one (the newest pin first); the list button shows
// all of them. Unpinning needs the capability `pins` of the account (`canPin`).
Rectangle {
    id: root
    property string accountId
    property string convId
    property bool canPin: false
    // `Convo.pinnedJson` is a map of "<account>|<conversation>" to the pins, oldest first.
    readonly property var pins: (Util.parseObject(Convo.pinnedJson) || {})[accountId + "|" + convId] || []
    property int shown: 0
    signal jumpRequested(string messageId)
    signal unpinRequested(string messageId)

    visible: canPin && pins.length > 0
    implicitHeight: visible ? Math.max(Theme.control, row.implicitHeight + Theme.s2) : 0
    color: Theme.panel
    Accessible.role: Accessible.Pane
    Accessible.name: App.tr("pins-bar", App.revision)

    // The newest pin is shown first; a change of the list starts over.
    onPinsChanged: shown = Math.max(0, pins.length - 1)
    readonly property var current: pins.length > 0 ? pins[Math.min(shown, pins.length - 1)] : null

    function jumpCurrent() {
        if (!current)
            return
        jumpRequested(current.id)
        shown = shown > 0 ? shown - 1 : pins.length - 1
    }

    RowLayout {
        id: row
        anchors.fill: parent
        anchors.leftMargin: Theme.s4
        anchors.rightMargin: Theme.s2
        spacing: Theme.s2
        Icon {
            name: "push-pin"
            color: Theme.accent
            size: Theme.px(18)
        }
        Item {
            id: line
            objectName: "pinLine"
            Layout.fillWidth: true
            implicitHeight: lineText.implicitHeight
            activeFocusOnTab: true
            Accessible.role: Accessible.Button
            Accessible.name: App.trArgs("pins-jump", JSON.stringify({ n: root.shown + 1, total: root.pins.length,
                sender: root.current ? root.current.sender : "", preview: root.current ? root.current.preview : "" }), App.revision)
            Accessible.onPressAction: root.jumpCurrent()
            Keys.onReturnPressed: root.jumpCurrent()
            Keys.onSpacePressed: root.jumpCurrent()
            Txt {
                id: lineText
                width: parent.width
                text: root.current ? root.current.sender + ": " + root.current.preview : ""
                elide: Text.ElideRight
                wrapMode: Text.NoWrap
                color: Theme.text
            }
            MouseArea {
                anchors.fill: parent
                cursorShape: Qt.PointingHandCursor
                onClicked: root.jumpCurrent()
            }
            Rectangle {
                anchors.fill: parent
                visible: line.activeFocus
                color: "transparent"
                border.width: 2
                border.color: Theme.focus
                radius: Theme.radiusS
            }
        }
        Txt {
            visible: root.pins.length > 1
            text: (root.shown + 1) + "/" + root.pins.length
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            wrapMode: Text.NoWrap
        }
        IconButton {
            id: listButton
            objectName: "pinList"
            visible: root.pins.length > 1
            glyph: "caret-down"
            tip: App.tr("pins-list", App.revision)
            onClicked: root.openList()
        }
        IconButton {
            objectName: "pinRemove"
            glyph: "x"
            tip: App.tr("pins-unpin", App.revision)
            onClicked: if (root.current) root.unpinRequested(root.current.id)
        }
    }
    Rectangle {
        anchors.bottom: parent.bottom
        width: parent.width
        height: 1
        color: Theme.line
    }
    // The list of all pins (the caret button; the screenshot hook opens it too).
    function openList() {
        if (pins.length > 1)
            listMenu.popup(listButton, listButton.width - Theme.px(320), listButton.height)
    }
    AppMenu {
        id: listMenu
        background: Rectangle {
            implicitWidth: Theme.px(320)
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
        }
        Repeater {
            model: root.pins.slice().reverse()
            delegate: MenuItem {
                id: entry
                required property var modelData
                objectName: "pinEntry"
                text: Util.shortText(modelData.sender + ": " + modelData.preview, 80)
                // The sender's text as text: the entry's own label reads markup (an `<img>`
                // loads from its server, and ends the program on Qt 6.12).
                contentItem: Txt {
                    text: entry.text
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    verticalAlignment: Text.AlignVCenter
                }
                onTriggered: root.jumpRequested(modelData.id)
            }
        }
    }
}
