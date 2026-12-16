import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// A toggle in the filter bar of the search (sidebar colours). `on` is the state; `toggledTo` fires on input.
Button {
    id: root
    property string label
    property bool on: false
    property color dotColor: "transparent"
    property string dotAbbr
    signal toggledTo(bool on)

    implicitHeight: Theme.control
    implicitWidth: Math.max(Theme.control, row.implicitWidth + 2 * Theme.s3)
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    checkable: true
    checked: on
    onClicked: toggledTo(!on)
    Keys.onReturnPressed: clicked()
    Keys.onEnterPressed: clicked()
    Accessible.role: Accessible.CheckBox
    Accessible.name: label
    Accessible.checked: on

    background: Rectangle {
        radius: Theme.radiusM
        color: root.on ? Theme.sidebarSelected : root.hovered ? Theme.sidebarHover : "transparent"
        border.width: root.visualFocus ? 3 : 1
        border.color: root.visualFocus ? Theme.sidebarFocus : root.on ? Theme.sidebarText : Theme.sidebarOutline
    }
    contentItem: Row {
        id: row
        spacing: Theme.s2
        AccountDot {
            visible: root.dotAbbr !== ""
            accountColor: root.dotColor
            abbr: root.dotAbbr
            label: ""
            size: Theme.px(14)
            night: true
            tip: false
            anchors.verticalCenter: parent.verticalCenter
        }
        Icon {
            visible: root.on
            name: "check"
            size: Theme.px(14)
            color: Theme.sidebarText
            anchors.verticalCenter: parent.verticalCenter
        }
        Txt {
            text: root.label
            color: Theme.sidebarText
            font.bold: root.on
            font.pixelSize: Theme.fontSmall
            wrapMode: Text.NoWrap
            anchors.verticalCenter: parent.verticalCenter
        }
    }
}
