import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQml.Models
import eu.whinchat.app

// Ctrl+K: find a conversation of any account by typing a few letters of its title, account
// or last message, or run a command (open a settings page, show the reply-later list, pause the
// notifications, ...). Conversations come first, the commands that match follow. A query that
// starts with ">" lists commands only, one that starts with "@" direct conversations only. Up and
// Down choose, Enter opens the conversation or runs the command, Escape closes. The list of one
// area is all the core hands over, so the switcher shows the area "All" while it is open and puts
// the earlier area back when it is closed without a choice. Commands come from the core
// (`Quick.commands`), where features register them.
Popup {
    id: root
    signal chosen(string accountId, string convId)

    property string query: ""
    property var results: []
    property string areaBefore: ""
    property bool picked: false
    // A command was chosen: it runs once the popup is closed and the area is back.
    property string pendingCommand: ""
    // ">" or "@" typed first narrows the list; `needle` is the rest.
    readonly property string mode: modeOf(query)
    readonly property string needle: needleOf(query)
    readonly property int maxCommands: 8
    readonly property alias field: field
    readonly property alias view: view

    function modeOf(text) { return text.startsWith(">") ? "commands" : text.startsWith("@") ? "people" : "all" }
    function needleOf(text) { return modeOf(text) === "all" ? text : text.slice(1) }

    // `start` is "" (conversations and commands), ">" (commands) or "@" (people).
    function show(start) {
        picked = false
        pendingCommand = ""
        areaBefore = App.currentArea
        if (areaBefore !== "")
            App.selectArea("")
        field.clear()
        if (start)
            field.text = start
        refilter()
        open()
    }
    // Best matches first; with no query the list keeps the order of the sidebar (newest first).
    // The commands that match come after the conversations.
    function refilter() {
        const out = []
        // From `query` itself: the bindings of `mode` and `needle` may not have run yet when
        // this is called from onQueryChanged.
        const mode = modeOf(query)
        const q = needleOf(query)
        if (mode !== "commands") {
            for (let i = 0; i < rows.items.count; i++) {
                const r = rows.items.get(i).model
                if (mode === "people" && r.kind !== "direct")
                    continue
                const own = Util.fuzzy(q, r.title)
                const withAccount = Util.fuzzy(q, r.accountName + " " + r.accountAbbr + " " + r.title)
                const inPreview = Util.fuzzy(q, r.preview)
                const best = Math.max(own >= 0 ? own * 3 : -1, withAccount >= 0 ? withAccount * 2 : -1, inPreview)
                if (best < 0 && q.trim() !== "")
                    continue
                out.push({ type: "conv", accountId: r.accountId, convId: r.convId, key: r.key, title: r.title, preview: r.preview,
                           accountName: r.accountName, accountAbbr: r.accountAbbr, accountColor: r.accountColor,
                           level: r.level, unread: r.unread, muted: r.muted, kind: r.kind, score: best, order: i })
            }
            out.sort((a, b) => b.score - a.score || a.order - b.order)
        }
        if (mode !== "people") {
            // Without a query only the commands of the ">" list are shown; conversations stay first.
            if (mode === "commands" || q.trim() !== "") {
                for (const c of Util.parse(Quick.commands(q, maxCommands)))
                    out.push({ type: "cmd", id: c.id, title: c.title, preview: "", accountId: "", convId: "", accountName: "", accountAbbr: "",
                                   accountColor: "", level: "unknown", unread: 0, muted: false, kind: "cmd" })
            }
        }
        results = out
        view.currentIndex = out.length > 0 ? 0 : -1
    }
    function choose(i) {
        if (i < 0 || i >= results.length)
            return
        const r = results[i]
        if (r.type === "cmd") {
            // The area comes back first (the command may change it), then the command runs.
            pendingCommand = r.id
            close()
            return
        }
        picked = true
        close()
        chosen(r.accountId, r.convId)
    }
    onQueryChanged: refilter()
    // Closed without a choice: the area the person was in comes back.
    onClosed: {
        if (!picked && areaBefore !== "")
            App.selectArea(areaBefore)
        if (pendingCommand !== "") {
            const id = pendingCommand
            pendingCommand = ""
            Quick.runCommand(id)
        }
    }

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
                Accessible.name: modelData.type === "cmd" ? modelData.title + ", " + App.tr("palette-command", App.revision)
                    : modelData.title + ", " + modelData.accountName
                    + (modelData.unread > 0 ? ", " + App.trArgs("unread-count", JSON.stringify({ n: modelData.unread }), App.revision) : "")
                Accessible.description: modelData.type === "cmd" ? "" : App.tr("level-" + modelData.level, App.revision)
                Accessible.selected: current
                Accessible.onPressAction: root.choose(index)
                HoverHandler { id: hover }
                TapHandler { onTapped: root.choose(item.index) }
                RowLayout {
                    anchors.fill: parent
                    anchors.leftMargin: Theme.s3
                    anchors.rightMargin: Theme.s3
                    spacing: Theme.s3
                    // A command: a mark with a prompt sign instead of the account.
                    Rectangle {
                        visible: item.modelData.type === "cmd"
                        Layout.preferredWidth: Theme.px(26)
                        Layout.preferredHeight: Theme.px(26)
                        radius: Theme.radiusS
                        color: Theme.hover
                        border.color: Theme.line
                        Txt {
                            anchors.centerIn: parent
                            text: ">"
                            font.bold: true
                            wrapMode: Text.NoWrap
                            Accessible.ignored: true
                        }
                    }
                    // The account: its colour and its abbreviation as text.
                    AccountDot {
                        visible: item.modelData.type !== "cmd"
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
                            text: item.modelData.type === "cmd" ? App.tr("palette-command", App.revision)
                                : item.modelData.accountName + (item.modelData.preview !== "" ? " · " + item.modelData.preview : "")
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
