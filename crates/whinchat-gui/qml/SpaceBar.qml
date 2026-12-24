import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The space switcher of the sidebar (Matrix): "all conversations" and one chip per space, nested
// spaces indented by an arrow. A chosen space filters the conversation list; an invitation opens
// the room dialog instead. Only there when a backend with spaces has some (App.spacesJson, see
// docs/gui-contract.md).
ColumnLayout {
    id: root
    readonly property var view: Util.parseObject(App.spacesJson) || { available: false, current: "", spaces: [] }
    readonly property var spaces: view.spaces || []
    readonly property var current: spaces.find(sp => sp.selected) || null
    // The dialog of the rooms of a space (or of the invitation to it) opens in the window.
    signal roomsRequested(string accountId, string spaceId, string name, bool invited)
    // "Mark all as read" of the chosen space; the window asks first.
    signal markAllReadRequested(string accountId, string spaceId, string name)

    visible: view.available === true
    spacing: Theme.s1
    Accessible.role: Accessible.Grouping
    Accessible.name: App.tr("spaces-switcher", App.revision)

    Flickable {
        Layout.fillWidth: true
        Layout.preferredHeight: Math.min(flow.implicitHeight, Theme.px(108))
        contentHeight: flow.implicitHeight
        boundsBehavior: Flickable.StopAtBounds
        clip: true
        Flow {
            id: flow
            width: parent.width
            spacing: Theme.s1
            FilterChip {
                label: App.tr("spaces-all", App.revision)
                on: root.view.current === ""
                onToggledTo: App.selectSpace("", "")
            }
            Repeater {
                model: root.spaces
                delegate: FilterChip {
                    required property var modelData
                    label: {
                        const name = (modelData.depth > 0 ? "\u203a " : "") + modelData.name
                        if (modelData.invited)
                            return App.trArgs("spaces-chip-invited", JSON.stringify({ name: name }), App.revision)
                        return modelData.unread > 0
                            ? App.trArgs("spaces-chip-unread", JSON.stringify({ name: name, count: modelData.unread }), App.revision)
                            : name
                    }
                    on: modelData.selected
                    onToggledTo: {
                        if (modelData.invited)
                            root.roomsRequested(modelData.account, modelData.id, modelData.name, true)
                        else
                            App.selectSpace(modelData.selected ? "" : modelData.account, modelData.selected ? "" : modelData.id)
                    }
                }
            }
        }
    }
    AppButton {
        visible: root.current !== null
        kind: "ghost"
        glyph: "users-three"
        text: App.tr("spaces-rooms-button", App.revision)
        onClicked: root.roomsRequested(root.current.account, root.current.id, root.current.name, false)
    }
    AppButton {
        objectName: "spaceMarkReadButton"
        visible: root.current !== null && root.current.unread > 0
        kind: "ghost"
        glyph: "checks"
        text: App.tr("spaces-mark-read", App.revision)
        onClicked: root.markAllReadRequested(root.current.account, root.current.id, root.current.name)
    }
}
