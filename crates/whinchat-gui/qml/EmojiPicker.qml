import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "Emoji.js" as Emoji

// Picks one emoji: a search field, the categories and a grid. With `allowed` set (the
// reactions a backend accepts) only those are offered, without search and categories.
// The list is built into the program (Emoji.js); nothing is fetched. Arrow keys move in
// the grid, Enter or Space picks, Escape closes. The emoji used last (kept on this computer by
// the core, `Comfort`) come first: as the category "Recently used", and in the restricted
// list in front of the others. Only those the list offers are shown.
Popup {
    id: root
    // Empty: every emoji of the list. Otherwise only these.
    property var allowed: []
    property string category: Emoji.ids()[0]
    readonly property bool restricted: allowed && allowed.length > 0
    readonly property string query: search.text.trim()
    // The emoji used last that this picker may offer, newest first.
    readonly property var recents: (Util.parse(Comfort.recentEmojiJson) || []).filter(e => !restricted || allowed.indexOf(e) >= 0)
    readonly property var tabs: (recents.length > 0 && !restricted ? ["recent"] : []).concat(Emoji.ids())
    readonly property var shown: restricted ? recents.concat(allowed.filter(e => recents.indexOf(e) < 0))
        : query !== "" ? Emoji.search(query) : category === "recent" ? recents : Emoji.ofCategory(category)
    readonly property alias grid: grid
    signal picked(string emoji)

    // Above `item`, and above `over` too (the text field beside the button) so it stays visible.
    function openFor(item, over) {
        parent = Overlay.overlay
        const p = item.mapToItem(Overlay.overlay, 0, 0)
        const top = over ? Math.min(p.y, over.mapToItem(Overlay.overlay, 0, 0).y) : p.y
        x = Math.max(Theme.s2, Math.min(p.x, Overlay.overlay.width - width - Theme.s2))
        y = Math.max(Theme.s2, Math.min(top - height - Theme.s1, Overlay.overlay.height - height - Theme.s2))
        open()
    }

    width: Math.min(Theme.px(340), (Overlay.overlay ? Overlay.overlay.width : 400) - 2 * Theme.s2)
    height: Math.min(Theme.px(restricted ? 64 : 340), (Overlay.overlay ? Overlay.overlay.height : 400) - 2 * Theme.s2)
    padding: Theme.s2
    focus: true
    closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutside
    onAboutToShow: {
        search.clear()
        if (recents.length > 0 && !restricted)
            category = "recent"
        else if (category === "recent")
            category = Emoji.ids()[0]
    }
    onOpened: (restricted ? grid : search).forceActiveFocus()

    background: Rectangle {
        radius: Theme.radiusM
        color: Theme.panel
        border.color: Theme.line
    }
    contentItem: ColumnLayout {
        spacing: Theme.s2
        Accessible.role: Accessible.Dialog
        Accessible.name: App.tr("emoji-picker-title", App.revision)
        InputField {
            id: search
            visible: !root.restricted
            Layout.fillWidth: true
            glyph: "magnifying-glass"
            clearable: true
            placeholderText: App.tr("emoji-search", App.revision)
            Accessible.name: App.tr("emoji-search", App.revision)
            Keys.onDownPressed: grid.forceActiveFocus()
        }
        Row {
            visible: !root.restricted && root.query === ""
            Layout.fillWidth: true
            spacing: 0
            Repeater {
                model: root.tabs
                delegate: Button {
                    id: tab
                    required property string modelData
                    objectName: "tab-" + modelData
                    readonly property bool current: root.category === modelData
                    width: Math.floor(parent.width / root.tabs.length)
                    height: Theme.control
                    hoverEnabled: true
                    focusPolicy: Qt.StrongFocus
                    Accessible.name: App.tr("emoji-cat-" + modelData, App.revision)
                    Accessible.checkable: true
                    Accessible.checked: current
                    ToolTip.text: Accessible.name
                    ToolTip.visible: hovered || visualFocus
                    ToolTip.delay: 600
                    onClicked: root.category = modelData
                    Keys.onReturnPressed: clicked()
                    background: Rectangle {
                        radius: Theme.radiusS
                        color: tab.current ? Theme.hover : tab.hovered ? Theme.hover : "transparent"
                        border.width: tab.visualFocus ? 2 : 0
                        border.color: Theme.focus
                        Rectangle {
                            visible: tab.current
                            anchors.bottom: parent.bottom
                            width: parent.width
                            height: 2
                            color: Theme.accent
                        }
                    }
                    contentItem: Text {
                        text: tab.modelData === "recent" ? "\u{1F552}" : Emoji.ofCategory(tab.modelData)[0]
                        textFormat: Text.PlainText
                        font.pixelSize: Theme.px(18)
                        horizontalAlignment: Text.AlignHCenter
                        verticalAlignment: Text.AlignVCenter
                    }
                }
            }
        }
        GridView {
            id: grid
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            model: root.shown
            cellWidth: Theme.px(40)
            cellHeight: Theme.px(40)
            keyNavigationEnabled: true
            currentIndex: 0
            activeFocusOnTab: true
            boundsBehavior: Flickable.StopAtBounds
            ScrollBar.vertical: AppScrollBar {}
            Accessible.role: Accessible.List
            Accessible.name: App.tr("emoji-picker-title", App.revision)
            Keys.onReturnPressed: if (currentItem) root.pick(currentItem.emoji)
            Keys.onEnterPressed: if (currentItem) root.pick(currentItem.emoji)
            Keys.onSpacePressed: if (currentItem) root.pick(currentItem.emoji)
            Keys.onUpPressed: event => {
                if (currentIndex < Math.floor(width / cellWidth) && search.visible)
                    search.forceActiveFocus()
                else
                    event.accepted = false
            }
            delegate: Item {
                id: cell
                required property string modelData
                required property int index
                readonly property string emoji: modelData
                width: grid.cellWidth
                height: grid.cellHeight
                Accessible.role: Accessible.Button
                Accessible.name: modelData
                Rectangle {
                    anchors.fill: parent
                    anchors.margins: 2
                    radius: Theme.radiusS
                    color: mouse.containsMouse ? Theme.hover : "transparent"
                    border.width: grid.activeFocus && cell.GridView.isCurrentItem ? 2 : 0
                    border.color: Theme.focus
                }
                Text {
                    anchors.centerIn: parent
                    text: cell.modelData
                    textFormat: Text.PlainText
                    font.pixelSize: Theme.px(22)
                }
                MouseArea {
                    id: mouse
                    anchors.fill: parent
                    hoverEnabled: true
                    onClicked: {
                        grid.currentIndex = cell.index
                        root.pick(cell.modelData)
                    }
                }
            }
        }
        Txt {
            visible: root.shown.length === 0
            text: App.tr("emoji-none", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
            horizontalAlignment: Text.AlignHCenter
        }
    }

    function pick(emoji) {
        Comfort.emojiUsed(emoji)
        picked(emoji)
        close()
    }
}
