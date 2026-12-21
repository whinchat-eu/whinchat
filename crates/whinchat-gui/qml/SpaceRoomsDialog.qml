import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The rooms of a space the account has not joined, each with a "Join" button; or, for an
// invitation, the one button that accepts it. What it shows follows App.spacesJson `rooms`.
AppDialog {
    id: root
    property string accountId: ""
    property string spaceId: ""
    property string spaceName: ""
    property bool invited: false
    readonly property var all: Util.parseObject(App.spacesJson) || { rooms: { state: "closed", items: [], error: "" } }
    // Only the answer for this space counts.
    readonly property var view: all.rooms || { state: "closed", items: [], error: "" }
    readonly property bool mine: view.account === accountId && view.space === spaceId
    readonly property string phase: mine ? view.state : "loading"
    readonly property var rooms: mine ? (view.items || []).filter(r => !r.joined) : []

    title: invited
        ? App.trArgs("spaces-invite-title", JSON.stringify({ name: spaceName }), App.revision)
        : App.trArgs("spaces-rooms-title", JSON.stringify({ name: spaceName }), App.revision)
    preferredWidth: Theme.px(520)

    function show(account, space, name, isInvite) {
        accountId = account
        spaceId = space
        spaceName = name
        invited = isInvite
        if (!isInvite)
            App.loadSpaceRooms(account, space)
        open()
    }
    onClosed: App.closeSpaceRooms()

    // An invitation: one button.
    Txt {
        visible: root.invited
        text: App.tr("spaces-invite-text", App.revision)
        Layout.fillWidth: true
    }
    AppButton {
        visible: root.invited
        kind: "primary"
        text: App.tr("spaces-invite-join", App.revision)
        onClicked: {
            App.joinSpaceRoom(root.accountId, root.spaceId)
            root.close()
        }
    }
    // The rooms.
    Txt {
        visible: !root.invited && root.phase === "ready" && root.rooms.length > 0
        text: App.tr("spaces-rooms-intro", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        visible: !root.invited && root.phase === "loading"
        text: App.tr("spaces-rooms-loading", App.revision)
        Layout.fillWidth: true
    }
    Txt {
        visible: !root.invited && root.phase === "failed"
        text: App.tr("spaces-rooms-failed", App.revision)
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    Txt {
        visible: !root.invited && root.mine && root.view.error !== ""
        text: root.view.error
        color: Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    Txt {
        visible: !root.invited && root.phase === "ready" && root.rooms.length === 0
        text: App.tr("spaces-rooms-empty", App.revision)
        Layout.fillWidth: true
    }
    Repeater {
        model: root.invited ? [] : root.rooms
        delegate: RowLayout {
            id: row
            required property var modelData
            spacing: Theme.s3
            Layout.fillWidth: true
            ColumnLayout {
                spacing: 0
                Layout.fillWidth: true
                Txt {
                    text: row.modelData.name
                    font.bold: true
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                Txt {
                    visible: !!row.modelData.topic
                    text: row.modelData.topic || ""
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                Txt {
                    text: [
                        row.modelData.space ? App.tr("spaces-rooms-space", App.revision) : "",
                        row.modelData.suggested ? App.tr("spaces-rooms-suggested", App.revision) : "",
                        App.trArgs("spaces-rooms-members", JSON.stringify({ count: row.modelData.members }), App.revision)
                    ].filter(t => t !== "").join(" \u00b7 ")
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
            }
            AppButton {
                enabled: !row.modelData.joining
                text: App.tr(row.modelData.joining ? "spaces-rooms-joining" : "spaces-rooms-join", App.revision)
                Accessible.name: App.trArgs("spaces-rooms-join-named", JSON.stringify({ name: row.modelData.name }), App.revision)
                onClicked: App.joinSpaceRoom(root.accountId, row.modelData.id)
            }
        }
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        Item { Layout.fillWidth: true }
        AppButton {
            text: App.tr("spaces-rooms-close", App.revision)
            onClicked: root.close()
        }
    }
}
