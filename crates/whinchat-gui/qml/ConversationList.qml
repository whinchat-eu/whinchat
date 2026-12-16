import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// Filtered list of conversations; emits `chosen(id)` on click or Enter.
Item {
    id: root
    property string filter: ""
    signal chosen(string id)

    readonly property var all: Util.parse(App.conversationsJson)
    readonly property var shown: {
        const f = filter.trim().toLowerCase()
        return f === "" ? all : all.filter(c => c.title.toLowerCase().includes(f))
    }

    onShownChanged: Util.sync(rows, shown)
    Component.onCompleted: Util.sync(rows, shown)

    ListModel {
        id: rows
    }

    function focusList() {
        view.forceActiveFocus()
    }

    function currentIndexOf(id) {
        return shown.findIndex(c => c.id === id)
    }

    ListView {
        id: view
        anchors.fill: parent
        clip: true
        model: rows
        spacing: 2
        keyNavigationEnabled: true
        activeFocusOnTab: true
        boundsBehavior: Flickable.StopAtBounds
        // rows.count: evaluate again once the rows are synced.
        currentIndex: rows.count > 0 ? root.currentIndexOf(App.currentConversation) : -1
        Accessible.role: Accessible.List
        Accessible.name: App.tr("conversations-title", App.revision)
        ScrollBar.vertical: AppScrollBar { night: true }
        Keys.onReturnPressed: if (currentItem) root.chosen(root.shown[currentIndex].id)
        Keys.onEnterPressed: if (currentItem) root.chosen(root.shown[currentIndex].id)

        delegate: ConversationItem {
            required property var modelData
            required property int index
            width: ListView.view.width
            c: modelData
            selected: modelData.id === App.currentConversation
            focused: view.activeFocus && ListView.isCurrentItem
            onActivated: {
                view.currentIndex = index
                root.chosen(modelData.id)
            }
        }
    }
    EmptyState {
        anchors.centerIn: parent
        width: parent.width - 2 * Theme.s4
        visible: root.shown.length === 0
        night: true
        glyph: root.all.length === 0 ? "chat-circle-dots" : "magnifying-glass"
        title: App.tr(root.all.length === 0 ? "conversations-empty" : "conversations-no-match", App.revision)
        hint: root.all.length === 0 ? App.tr("conversations-empty-hint", App.revision) : ""
    }
}
