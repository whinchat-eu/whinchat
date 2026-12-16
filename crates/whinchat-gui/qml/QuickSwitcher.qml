import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQml.Models
import eu.whinchat.app

// Ctrl+K: find a conversation of any account by typing a few letters of its title, account
// or last message. Up and Down choose, Enter opens it (in the pane the person works in),
// Escape closes. The list of one area is all the core hands over, so the switcher shows the
// area "All" while it is open and puts the earlier area back when it is closed without a choice.
Popup {
    id: root
    signal chosen(string accountId, string convId)

    property string query: ""
    property var results: []
    property string areaBefore: ""
    property bool picked: false
    readonly property alias field: field
    readonly property alias view: view

    function show() {
        picked = false
        areaBefore = App.currentArea
        if (areaBefore !== "")
            App.selectArea("")
        field.clear()
        refilter()
        open()
    }
    // Best matches first; with no query the list keeps the order of the sidebar (newest first).
    function refilter() {
        const out = []
        for (let i = 0; i < rows.items.count; i++) {
            const r = rows.items.get(i).model
            const own = Util.fuzzy(query, r.title)
            const withAccount = Util.fuzzy(query, r.accountName + " " + r.accountAbbr + " " + r.title)
            const inPreview = Util.fuzzy(query, r.preview)
            const best = Math.max(own >= 0 ? own * 3 : -1, withAccount >= 0 ? withAccount * 2 : -1, inPreview)
            if (best < 0 && query.trim() !== "")
                continue
            out.push({ accountId: r.accountId, convId: r.convId, key: r.key, title: r.title, preview: r.preview,
                       accountName: r.accountName, accountAbbr: r.accountAbbr, accountColor: r.accountColor,
                       level: r.level, unread: r.unread, muted: r.muted, kind: r.kind, score: best, order: i })
        }
        out.sort((a, b) => b.score - a.score || a.order - b.order)
        results = out
        view.currentIndex = out.length > 0 ? 0 : -1
    }
    function choose(i) {
        if (i < 0 || i >= results.length)
            return
        picked = true
        const r = results[i]
        close()
        chosen(r.accountId, r.convId)
    }
    onQueryChanged: refilter()
    // Closed without a choice: the area the person was in comes back.
    onClosed: if (!picked && areaBefore !== "") App.selectArea(areaBefore)

    DelegateModel {
        id: rows
        model: ConversationsModel
        delegate: Item {}
        items.onChanged: if (root.visible) root.refilter()
    }

    modal: true
    focus: true
    x: Math.round(((Overlay.overlay ? Overlay.overlay.width : 800) - width) / 2)
    y: Math.round((Overlay.overlay ? Overlay.overlay.height : 600) * 0.12)
    width: Math.min(Theme.px(560), (Overlay.overlay ? Overlay.overlay.width : 800) - 2 * Theme.s4)
    padding: Theme.s3
    closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutside
    onOpened: field.forceActiveFocus()

    Overlay.modal: Rectangle { color: Theme.scrim }
    background: Rectangle {
        radius: Theme.radiusL
        color: Theme.panel
        border.width: Theme.highContrast ? 2 : 1
        border.color: Theme.highContrast ? Theme.outline : Theme.line
    }
    contentItem: ColumnLayout {
        spacing: Theme.s2
        InputField {
            id: field
            glyph: "magnifying-glass"
            clearable: true
            placeholderText: App.tr("shortcut-switcher-placeholder", App.revision)
            Accessible.name: App.tr("shortcut-switcher", App.revision)
            Accessible.description: App.tr("shortcut-switcher-hint", App.revision)
            Layout.fillWidth: true
            onTextChanged: root.query = text
            Keys.onDownPressed: view.incrementCurrentIndex()
            Keys.onUpPressed: view.decrementCurrentIndex()
            Keys.onPressed: event => {
                if (event.key === Qt.Key_PageDown) { view.currentIndex = Math.min(view.count - 1, view.currentIndex + 5); event.accepted = true }
                else if (event.key === Qt.Key_PageUp) { view.currentIndex = Math.max(0, view.currentIndex - 5); event.accepted = true }
            }
            onAccepted: root.choose(view.currentIndex)
        }
        ListView {
            id: view
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(Math.max(count, 1) * (Theme.px(52) + spacing), Theme.px(52) * 7)
            clip: true
            spacing: 2
            model: root.results
            boundsBehavior: Flickable.StopAtBounds
            keyNavigationEnabled: false
            ScrollBar.vertical: AppScrollBar {}
            Accessible.role: Accessible.List
            Accessible.name: App.tr("shortcut-switcher-results", App.revision)
            delegate: Rectangle {
                id: item
                required property var modelData
                required property int index
                readonly property bool current: ListView.isCurrentItem
                width: ListView.view.width
                height: Theme.px(52)
                radius: Theme.radiusM
                color: current ? Theme.press : hover.hovered ? Theme.hover : "transparent"
                border.width: current ? 2 : 0
                border.color: Theme.focus
                Accessible.role: Accessible.ListItem
                Accessible.name: modelData.title + ", " + modelData.accountName
                    + (modelData.unread > 0 ? ", " + App.trArgs("unread-count", JSON.stringify({ n: modelData.unread }), App.revision) : "")
                Accessible.description: App.tr("level-" + modelData.level, App.revision)
                Accessible.selected: current
                Accessible.onPressAction: root.choose(index)
                HoverHandler { id: hover }
                TapHandler { onTapped: root.choose(item.index) }
                RowLayout {
                    anchors.fill: parent
                    anchors.leftMargin: Theme.s3
                    anchors.rightMargin: Theme.s3
                    spacing: Theme.s3
                    // The account: its colour and its abbreviation as text.
                    AccountDot {
                        accountColor: item.modelData.accountColor
                        abbr: item.modelData.accountAbbr
                        label: item.modelData.accountName
                        size: Theme.px(26)
                        showAbbr: true
                        tip: false
                    }
                    ColumnLayout {
                        spacing: 0
                        Layout.fillWidth: true
                        Txt {
                            text: item.modelData.title
                            font.bold: item.modelData.unread > 0
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                        }
                        Txt {
                            text: item.modelData.accountName + (item.modelData.preview !== "" ? " · " + item.modelData.preview : "")
                            color: Theme.muted
                            font.pixelSize: Theme.fontSmall
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                        }
                    }
                    Rectangle {
                        visible: item.modelData.unread > 0
                        height: Theme.px(20)
                        width: Math.max(Theme.px(20), badge.implicitWidth + Theme.s2)
                        radius: height / 2
                        color: item.modelData.muted ? Theme.line : Theme.accent
                        Txt {
                            id: badge
                            anchors.centerIn: parent
                            text: item.modelData.unread > 99 ? "99+" : String(item.modelData.unread)
                            color: item.modelData.muted ? Theme.text : Theme.accentText
                            font.bold: true
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.NoWrap
                        }
                    }
                    SecurityIcon {
                        visible: item.modelData.level !== "unknown"
                        level: item.modelData.level
                        size: Theme.px(16)
                        interactive: false
                        Accessible.ignored: true
                    }
                }
            }
        }
        Txt {
            visible: root.results.length === 0
            text: App.tr("conversations-no-match", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
            Layout.margins: Theme.s2
        }
    }
}
