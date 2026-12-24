import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// The quick switch of the focus profiles, under the own presence: shows the profile that is on
// (and when it ends) and starts, switches or ends one. "Edit profiles" opens their settings.
Button {
    id: root
    property bool night: false
    readonly property var profiles: Util.parse(Focus.profilesJson)
    readonly property bool running: Focus.activeId !== ""
    readonly property var active: Util.parseObject(Focus.activeJson)
    // A status for several accounts runs (no named profile).
    readonly property bool shared: running && active !== null && active.shared === true
    readonly property string label: shared
        ? App.trArgs("shared-status-active-until", JSON.stringify({ presence: App.tr("presence-" + active.presence, App.revision), time: Util.clockTime(Focus.endMs) }), App.revision)
        : running
        ? (Focus.endMs > 0
            ? App.trArgs("focus-active-until", JSON.stringify({ name: Focus.activeName, time: Util.clockTime(Focus.endMs) }), App.revision)
            : App.trArgs("focus-active", JSON.stringify({ name: Focus.activeName }), App.revision))
        : App.tr("focus-off", App.revision)
    readonly property color fg: night ? Theme.sidebarText : Theme.text
    readonly property alias menu: menu
    signal editRequested

    function openMenu() { menu.popup(0, height + Theme.s1) }
    function closeMenu() { menu.close() }

    implicitHeight: Theme.control
    implicitWidth: row.implicitWidth + 2 * Theme.s3
    hoverEnabled: true
    focusPolicy: Qt.StrongFocus
    Accessible.name: App.tr("focus-menu-tip", App.revision) + ": " + label
    ToolTip.text: App.tr("focus-menu-tip", App.revision)
    ToolTip.visible: hovered || visualFocus
    ToolTip.delay: 600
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
        Icon {
            name: "bell-slash"
            size: Theme.px(16)
            color: root.running ? (root.night ? Theme.accent : Theme.link) : (root.night ? Theme.sidebarMuted : Theme.muted)
            anchors.verticalCenter: parent.verticalCenter
        }
        Txt {
            text: root.label
            color: root.running ? root.fg : (root.night ? Theme.sidebarMuted : Theme.muted)
            font.bold: root.running
            elide: Text.ElideRight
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
        width: Theme.px(260)
        background: Rectangle {
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
        }
        Repeater {
            model: root.profiles
            MenuItem {
                required property var modelData
                implicitHeight: Theme.control
                text: (modelData.id === Focus.activeId ? "\u2713 " : "") + modelData.name
                font.bold: modelData.id === Focus.activeId
                onTriggered: Focus.start(modelData.id, 0)
            }
        }
        MenuItem {
            visible: root.profiles.length === 0
            height: visible ? implicitHeight : 0
            text: App.tr("focus-none", App.revision)
            enabled: false
        }
        MenuSeparator {}
        MenuItem {
            visible: root.running
            height: visible ? implicitHeight : 0
            text: App.tr(root.shared ? "shared-status-end" : "focus-end", App.revision)
            onTriggered: Focus.end()
        }
        MenuItem {
            text: App.tr("focus-edit", App.revision)
            onTriggered: root.editRequested()
        }
    }
}
