import QtQuick
import eu.whinchat.app

// One row of the conversation list. `c` is an entry of conversationsJson.
Rectangle {
    id: root
    required property var c
    property bool selected: false
    property bool focused: false
    signal activated

    readonly property bool unread: c.unread > 0
    readonly property string kindIcon: c.kind === "group" ? "users-three"
        : c.kind === "channel" ? "hash" : c.kind === "notes" ? "notebook" : ""

    height: 68
    radius: Theme.radiusM
    color: selected ? Theme.sidebarSelected : hover.hovered ? Theme.sidebarHover : "transparent"
    border.width: focused ? 2 : 0
    border.color: Theme.sidebarFocus

    Accessible.role: Accessible.ListItem
    Accessible.name: c.title + (unread ? ", " + App.trArgs("unread-count", JSON.stringify({ n: c.unread }), App.revision) : "")
        + (c.muted ? ", " + App.tr("conversation-muted", App.revision) : "")
    Accessible.selected: selected
    Accessible.onPressAction: root.activated()

    HoverHandler { id: hover }
    TapHandler { onTapped: root.activated() }

    Row {
        anchors.fill: parent
        anchors.margins: Theme.s3
        spacing: Theme.s3

        Avatar {
            name: root.c.title
            glyph: root.kindIcon
            size: 44
            anchors.verticalCenter: parent.verticalCenter
        }
        Column {
            width: parent.width - 44 - Theme.s3
            anchors.verticalCenter: parent.verticalCenter
            spacing: 2

            Item {
                width: parent.width
                height: title.implicitHeight
                Txt {
                    id: title
                    text: root.c.title
                    color: Theme.sidebarText
                    font.bold: root.unread
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    width: parent.width - stamp.implicitWidth - Theme.s2
                }
                Txt {
                    id: stamp
                    anchors.right: parent.right
                    anchors.verticalCenter: title.verticalCenter
                    text: Util.shortTime(root.c.lastActivityMs)
                    color: Theme.sidebarMuted
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.NoWrap
                }
            }
            Item {
                width: parent.width
                height: previewText.implicitHeight
                Txt {
                    id: previewText
                    text: root.c.preview
                    color: Theme.sidebarMuted
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    width: parent.width - marks.width - (marks.width > 0 ? Theme.s2 : 0)
                }
                Row {
                    id: marks
                    anchors.right: parent.right
                    anchors.verticalCenter: previewText.verticalCenter
                    spacing: Theme.s1
                    Icon {
                        visible: root.c.muted
                        name: "bell-slash"
                        size: 16
                        color: Theme.sidebarMuted
                        anchors.verticalCenter: parent.verticalCenter
                    }
                    Rectangle {
                        visible: root.unread
                        height: 20
                        width: Math.max(20, badge.implicitWidth + Theme.s2)
                        radius: height / 2
                        // Muted conversations count quietly, others in orange.
                        color: root.c.muted ? Theme.sidebarLine : Theme.accent
                        Txt {
                            id: badge
                            anchors.centerIn: parent
                            text: root.c.unread > 99 ? "99+" : String(root.c.unread)
                            color: root.c.muted ? Theme.sidebarText : Theme.accentText
                            font.bold: true
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.NoWrap
                        }
                    }
                }
            }
        }
    }
}
