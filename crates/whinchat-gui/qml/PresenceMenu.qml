import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// Shows the own presence of the selected conversation's account (all accounts when none is
// selected) and lets the user pick another one (or "auto").
Button {
    id: root
    property bool night: false
    readonly property var choices: ["available", "busy", "dnd", "away", "brb", "offline", "auto"]
    readonly property color fg: night ? Theme.sidebarText : Theme.text
    // "For several accounts…": the dialog of the status with an end (SharedStatusDialog).
    signal sharedRequested
    readonly property alias menu: menu

    function label(name) {
        return App.tr(name === "auto" ? "presence-auto" : "presence-" + name, App.revision)
    }

    implicitHeight: Theme.control
    implicitWidth: row.implicitWidth + 2 * Theme.s3
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    readonly property bool forAccount: App.currentAccountId !== ""
    readonly property string tip: forAccount
        ? App.trArgs("presence-menu-tip-account", JSON.stringify({ account: App.currentAccountName }), App.revision)
        : App.tr("presence-menu-tip-all", App.revision)
    Accessible.name: tip + ": " + label(App.presence)
    ToolTip.text: tip
    ToolTip.visible: hovered || visualFocus
    ToolTip.delay: 600
    function openMenu() {
        menu.popup(0, height + Theme.s1)
    }
    function closeMenu() {
        menu.close()
    }

    onClicked: openMenu()

    background: Rectangle {
        radius: Theme.radiusM
        color: root.down ? (root.night ? Theme.sidebarSelected : Theme.press)
            : root.hovered ? (root.night ? Theme.sidebarHover : Theme.hover) : "transparent"
        border.width: root.visualFocus ? 2 : 0
        border.color: root.night ? Theme.sidebarFocus : Theme.focus
    }
    contentItem: Row {
        id: row
        spacing: Theme.s2
        AccountDot {
            visible: root.forAccount
            accountColor: App.currentAccountColor
            abbr: App.currentAccountAbbr
            label: App.currentAccountName
            size: Theme.px(12)
            night: root.night
            tip: false
            anchors.verticalCenter: parent.verticalCenter
        }
        PresenceDot {
            presence: App.presence
            size: Theme.px(16)
            ringColor: "transparent"
            night: root.night
            anchors.verticalCenter: parent.verticalCenter
        }
        Txt {
            text: root.label(App.presence)
            color: root.fg
            wrapMode: Text.NoWrap
            anchors.verticalCenter: parent.verticalCenter
        }
        Icon {
            name: "caret-down"
            size: Theme.px(14)
            color: root.night ? Theme.sidebarMuted : Theme.muted
            anchors.verticalCenter: parent.verticalCenter
        }
    }

    AppMenu {
        id: menu
        width: Theme.px(220)
        background: Rectangle {
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
        }
        Repeater {
            model: root.choices
            MenuItem {
                id: item
                required property string modelData
                implicitHeight: Theme.control
                onTriggered: App.setPresence(App.currentAccountId, modelData)
                Accessible.name: root.label(modelData)
                contentItem: Row {
                    spacing: Theme.s3
                    leftPadding: Theme.s3
                    PresenceDot {
                        visible: item.modelData !== "auto"
                        presence: item.modelData
                        size: Theme.px(20)
                        ringColor: "transparent"
                        anchors.verticalCenter: parent.verticalCenter
                    }
                    Icon {
                        visible: item.modelData === "auto"
                        name: "arrow-clockwise"
                        size: Theme.px(20)
                        anchors.verticalCenter: parent.verticalCenter
                    }
                    Txt {
                        text: root.label(item.modelData)
                        font.bold: item.modelData === App.presence
                        anchors.verticalCenter: parent.verticalCenter
                    }
                }
                background: Rectangle {
                    radius: Theme.radiusS
                    color: item.highlighted ? Theme.hover : "transparent"
                    border.width: item.visualFocus ? 2 : 0
                    border.color: Theme.focus
                }
            }
        }
        MenuSeparator {}
        MenuItem {
            objectName: "sharedStatusItem"
            implicitHeight: Theme.control
            text: App.tr("shared-status-menu", App.revision)
            onTriggered: root.sharedRequested()
        }
    }
}
