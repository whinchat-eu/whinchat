import QtQuick
import QtQuick.Controls.Basic
import QtQml.Models
import eu.whinchat.app

// The shared list of the selected area, filtered by `filter` (title, preview, account
// label); emits `chosen(accountId, convId)` on click or Enter.
Item {
    id: root
    property string filter: ""
    signal chosen(string accountId, string convId)

    // The badge with the account colour only makes sense with more than one account.
    readonly property bool multiAccount: accountCount.count > 1
    readonly property int shown: view.count

    function focusList() {
        view.forceActiveFocus()
    }
    function matches(row, text) {
        const f = text.trim().toLowerCase()
        return f === "" || row.title.toLowerCase().includes(f) || row.preview.toLowerCase().includes(f)
            || row.accountName.toLowerCase().includes(f)
    }
    function refilter() {
        for (let i = 0; i < rows.items.count; i++) {
            const it = rows.items.get(i)
            it.inShown = matches(it.model, filter)
        }
    }
    onFilterChanged: refilter()

    Repeater {
        id: accountCount
        model: AccountsModel
        delegate: Item {}
    }

    DelegateModel {
        id: rows
        model: ConversationsModel
        filterOnGroup: "shown"
        groups: DelegateModelGroup {
            name: "shown"
            includeByDefault: true
        }
        items.onChanged: root.refilter()
        delegate: ConversationItem {
            id: item
            required property int index
            width: ListView.view.width
            showAccount: root.multiAccount
            selected: key === App.currentKey
            focused: view.activeFocus && ListView.isCurrentItem
            onActivated: {
                view.currentIndex = index
                root.chosen(accountId, convId)
            }
        }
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
        Accessible.role: Accessible.List
        Accessible.name: App.tr("conversations-title", App.revision)
        ScrollBar.vertical: AppScrollBar { night: true }
        Keys.onReturnPressed: if (currentItem) currentItem.activated()
        Keys.onEnterPressed: if (currentItem) currentItem.activated()
    }
    EmptyState {
        anchors.centerIn: parent
        width: parent.width - 2 * Theme.s4
        visible: view.count === 0
        night: true
        glyph: root.filter.trim() === "" ? "chat-circle-dots" : "magnifying-glass"
        title: App.tr(root.filter.trim() === "" ? "conversations-empty" : "conversations-no-match", App.revision)
        hint: root.filter.trim() === "" ? App.tr("conversations-empty-hint", App.revision) : ""
    }
}
