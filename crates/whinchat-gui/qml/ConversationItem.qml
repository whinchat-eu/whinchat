import QtQuick
import eu.whinchat.app

// One row of the shared conversation list; the roles are those of ConversationsModel.
Rectangle {
    id: root
    required property string key
    required property string accountId
    required property string convId
    required property string title
    required property string kind
    required property string preview
    required property double lastActivityMs
    required property int unread
    required property bool muted
    required property string accountColor
    required property string accountAbbr
    required property string accountName
    required property string level
    // The account's helper process does not run: what the row shows may be out of date.
    // "Mark as unread": a dot until the conversation is opened (the list gives it with `model.markedUnread`).
    property bool markedUnread: false
    property bool stale: false
    property bool selected: false
    property bool focused: false
    property bool showAccount: true
    // "reply later": "" for none, "set" for a mark, "due" when its reminder time has come.
    property string later: ""
    // The conversation has a draft (the core keeps it, encrypted; the list knows only that it is there).
    property bool hasDraft: false
    signal activated
    signal contextRequested

    readonly property bool hasUnread: unread > 0
    readonly property bool dotOnly: markedUnread && unread === 0
    readonly property string kindIcon: kind === "group" ? "users-three"
        : kind === "channel" ? "hash" : kind === "notes" ? "notebook" : ""

    height: Theme.rowHeight
    opacity: stale ? 0.65 : 1
    radius: Theme.radiusM
    color: selected ? Theme.sidebarSelected : hover.hovered ? Theme.sidebarHover : "transparent"
    border.width: focused ? 2 : 0
    border.color: Theme.sidebarFocus

    Accessible.role: Accessible.ListItem
    Accessible.name: title + (showAccount ? ", " + accountName : "")
        + (level !== "unknown" ? ", " + App.tr("level-" + level, App.revision) : "")
        + (hasUnread ? ", " + App.trArgs("unread-count", JSON.stringify({ n: unread }), App.revision) : "")
        + (dotOnly ? ", " + App.tr("conversation-marked-unread", App.revision) : "")
        + (muted ? ", " + App.tr("conversation-muted", App.revision) : "")
        + (stale ? ", " + App.tr("process-conv-stale", App.revision) : "")
        + (later !== "" ? ", " + App.tr(later === "due" ? "later-marker-due" : "later-marker-set", App.revision) : "")
        + (hasDraft ? ", " + App.tr("conversation-has-draft", App.revision) : "")
    Accessible.selected: selected
    Accessible.onPressAction: root.activated()

    HoverHandler { id: hover }
    TapHandler { onTapped: root.activated() }
    TapHandler {
        acceptedButtons: Qt.RightButton
        onTapped: root.contextRequested()
    }
    TapHandler { onLongPressed: root.contextRequested() }

    Row {
        anchors.fill: parent
        anchors.margins: Theme.compact ? Theme.s2 : Theme.s3
        spacing: Theme.s3

        Avatar {
            name: root.title
            glyph: root.kindIcon
            size: Theme.listAvatar
            anchors.verticalCenter: parent.verticalCenter
        }
        Column {
            width: parent.width - Theme.listAvatar - Theme.s3
            anchors.verticalCenter: parent.verticalCenter
            spacing: 2

            Item {
                width: parent.width
                height: Math.max(titleText.implicitHeight, dot.visible ? dot.height : 0)
                AccountDot {
                    id: dot
                    visible: root.showAccount
                    accountColor: root.accountColor
                    abbr: root.accountAbbr
                    label: root.accountName
                    size: App.showAbbr ? Theme.px(22) : Theme.px(12)
                    showAbbr: App.showAbbr
                    night: true
                    anchors.verticalCenter: parent.verticalCenter
                }
                Txt {
                    id: titleText
                    x: dot.visible ? dot.width + Theme.s2 : 0
                    text: root.title
                    color: Theme.sidebarText
                    font.bold: root.hasUnread
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    width: parent.width - x - stamp.implicitWidth - Theme.s2
                }
                Txt {
                    id: stamp
                    anchors.right: parent.right
                    anchors.verticalCenter: titleText.verticalCenter
                    text: Util.shortTime(root.lastActivityMs)
                    color: Theme.sidebarMuted
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.NoWrap
                }
            }
            Item {
                width: parent.width
                height: Math.max(previewText.implicitHeight, Theme.px(20))
                Txt {
                    id: previewText
                    anchors.verticalCenter: parent.verticalCenter
                    text: root.preview
                    color: Theme.sidebarMuted
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    width: parent.width - marks.width - (marks.width > 0 ? Theme.s2 : 0)
                }
                Row {
                    id: marks
                    anchors.right: parent.right
                    anchors.verticalCenter: parent.verticalCenter
                    spacing: Theme.s1
                    // The draft is in the composer of the open conversation: the mark only shows elsewhere.
                    Icon {
                        objectName: "draftMark"
                        visible: root.hasDraft && !root.selected
                        name: "pencil-simple"
                        size: Theme.px(16)
                        color: Theme.sidebarMuted
                        anchors.verticalCenter: parent.verticalCenter
                        Accessible.ignored: true
                    }
                    Icon {
                        visible: root.later !== ""
                        name: "clock-fill"
                        size: Theme.px(16)
                        color: root.later === "due" ? Theme.accent : Theme.sidebarMuted
                        anchors.verticalCenter: parent.verticalCenter
                        Accessible.ignored: true
                    }
                    Icon {
                        visible: root.stale
                        name: "arrow-clockwise"
                        size: Theme.px(16)
                        color: Theme.warn
                        anchors.verticalCenter: parent.verticalCenter
                        Accessible.ignored: true
                    }
                    SecurityIcon {
                        visible: root.level !== "unknown"
                        level: root.level
                        size: Theme.px(16)
                        night: true
                        interactive: false
                        anchors.verticalCenter: parent.verticalCenter
                        Accessible.ignored: true
                    }
                    Icon {
                        visible: root.muted
                        name: "bell-slash"
                        size: Theme.px(16)
                        color: Theme.sidebarMuted
                        anchors.verticalCenter: parent.verticalCenter
                    }
                    Rectangle {
                        objectName: "markedUnreadDot"
                        visible: root.dotOnly
                        width: Theme.px(12)
                        height: width
                        radius: width / 2
                        anchors.verticalCenter: parent.verticalCenter
                        color: root.muted ? Theme.sidebarMuted : Theme.accent
                    }
                    Rectangle {
                        visible: root.hasUnread
                        height: Theme.px(20)
                        width: Math.max(20, badge.implicitWidth + Theme.s2)
                        radius: height / 2
                        anchors.verticalCenter: parent.verticalCenter
                        // Muted conversations count quietly, others in orange.
                        color: root.muted ? Theme.sidebarLine : Theme.accent
                        Txt {
                            id: badge
                            anchors.centerIn: parent
                            text: root.unread > 99 ? "99+" : String(root.unread)
                            color: root.muted ? Theme.sidebarText : Theme.accentText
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
