import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Chooses a snippet for the message field of a conversation: type its abbreviation or a part of its
// name, Up and Down choose, Enter inserts, Escape closes. An exact abbreviation comes first, then
// abbreviations that start with what was typed, then names. The chosen snippet is shown below the
// list with its placeholders filled in (expanded on this computer), and exactly that text goes into
// the message field: nothing is ever sent from here. A click chooses, a click on the chosen one (or a
// double click, or the Insert button) inserts.
Popup {
    id: root
    // The conversation the text goes to ({name} and {me} come from it).
    property string accountId: ""
    property string convId: ""
    property string query: ""
    readonly property var all: Util.parse(Quick.snippetsJson)
    property var results: []
    readonly property alias field: field
    readonly property alias view: view
    readonly property var current: view.currentIndex >= 0 && view.currentIndex < results.length ? results[view.currentIndex] : null
    // The chosen snippet as it would be inserted.
    readonly property string preview: current ? Quick.expand(current.id, accountId, convId) : ""
    signal chosen(string text)

    // 0 the exact abbreviation, 1 an abbreviation that starts with the query, 2 the name; -1 no match.
    function rank(s, q) {
        const a = (s.abbr || "").toLowerCase()
        if (q === "")
            return 2
        if (a !== "" && a === q)
            return 0
        if (a !== "" && a.indexOf(q) === 0)
            return 1
        return s.name.toLowerCase().indexOf(q) >= 0 || Util.fuzzy(q, s.name) >= 0 ? 2 : -1
    }
    function refilter() {
        // A leading "/" is how the list shows an abbreviation; it is not part of it.
        const q = query.trim().replace(/^\/+/, "").toLowerCase()
        const hits = []
        all.forEach((s, i) => {
            const r = rank(s, q)
            if (r >= 0)
                hits.push({ s: s, r: r, i: i })
        })
        // Within a rank the order of the core (by name) stays.
        hits.sort((x, y) => x.r - y.r || x.i - y.i)
        results = hits.map(h => h.s)
        view.currentIndex = results.length > 0 ? 0 : -1
    }
    function show(account, conv) {
        accountId = account
        convId = conv
        field.clear()
        query = ""
        refilter()
        open()
    }
    // Inserts the chosen snippet: the text of the preview, so what was read is what goes in.
    function choose() {
        if (!current)
            return
        const text = preview
        close()
        chosen(text)
    }
    // A click: the first one chooses (and shows the preview), one on the chosen snippet inserts it.
    function pick(i) {
        if (i === view.currentIndex)
            choose()
        else
            view.currentIndex = i
    }
    onAllChanged: if (visible) refilter()
    onQueryChanged: refilter()

    modal: true
    focus: true
    anchors.centerIn: Overlay.overlay
    width: Math.min(Theme.px(480), (Overlay.overlay ? Overlay.overlay.width : 800) - 2 * Theme.s4)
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
        Txt {
            text: App.tr("snippets-pick-title", App.revision)
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.Heading
        }
        InputField {
            id: field
            glyph: "magnifying-glass"
            clearable: true
            placeholderText: App.tr("snippets-pick-placeholder", App.revision)
            Accessible.name: App.tr("snippets-pick-title", App.revision)
            Accessible.description: App.tr("snippets-pick-hint", App.revision)
                + (root.preview !== "" ? " " + App.tr("snippets-preview", App.revision) + ": " + root.preview : "")
            Layout.fillWidth: true
            onTextChanged: root.query = text
            Keys.onDownPressed: view.incrementCurrentIndex()
            Keys.onUpPressed: view.decrementCurrentIndex()
            onAccepted: root.choose()
        }
        ListView {
            id: view
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(Math.max(count, 1) * (Theme.px(48) + spacing), Theme.px(48) * 6)
            clip: true
            spacing: 2
            model: root.results
            boundsBehavior: Flickable.StopAtBounds
            keyNavigationEnabled: false
            ScrollBar.vertical: AppScrollBar {}
            Accessible.role: Accessible.List
            Accessible.name: App.tr("snippets-pick-title", App.revision)
            delegate: Rectangle {
                id: item
                required property var modelData
                required property int index
                readonly property bool current: ListView.isCurrentItem
                width: ListView.view.width
                height: Theme.px(48)
                radius: Theme.radiusM
                color: current ? Theme.press : hover.hovered ? Theme.hover : "transparent"
                border.width: current ? 2 : 0
                border.color: Theme.focus
                Accessible.role: Accessible.ListItem
                Accessible.name: modelData.abbr ? modelData.name + ", /" + modelData.abbr : modelData.name
                Accessible.description: modelData.text
                Accessible.selected: current
                Accessible.onPressAction: root.pick(index)
                HoverHandler { id: hover }
                // (the second tap of a double click is a tap on the chosen one: it inserts)
                TapHandler { onTapped: root.pick(item.index) }
                Column {
                    anchors.fill: parent
                    anchors.leftMargin: Theme.s3
                    anchors.rightMargin: Theme.s3
                    anchors.verticalCenter: parent.verticalCenter
                    Item { width: 1; height: Theme.s1 }
                    Row {
                        width: parent.width
                        spacing: Theme.s2
                        Txt {
                            id: nameText
                            width: Math.min(implicitWidth, parent.width - (abbrText.visible ? abbrText.width + parent.spacing : 0))
                            text: item.modelData.name
                            font.bold: true
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                        }
                        Txt {
                            id: abbrText
                            visible: !!item.modelData.abbr
                            text: "/" + (item.modelData.abbr || "")
                            color: Theme.muted
                            wrapMode: Text.NoWrap
                        }
                    }
                    Txt {
                        width: parent.width
                        text: item.modelData.text.replace(/\s+/g, " ")
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                    }
                }
            }
        }
        Txt {
            visible: root.results.length === 0
            text: App.tr(root.all.length === 0 ? "snippets-pick-none" : "snippets-pick-no-match", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
            Layout.margins: Theme.s2
        }
        // The chosen snippet as it goes into the message field.
        Txt {
            visible: root.current !== null
            text: App.tr("snippets-preview", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Rectangle {
            visible: root.current !== null
            Layout.fillWidth: true
            implicitHeight: previewText.implicitHeight + 2 * Theme.s2
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
            Txt {
                id: previewText
                objectName: "snippetPreview"
                anchors.fill: parent
                anchors.margins: Theme.s2
                text: root.preview
                maximumLineCount: 8
                elide: Text.ElideRight
                Accessible.role: Accessible.StaticText
                Accessible.name: App.tr("snippets-preview", App.revision) + ": " + root.preview
            }
        }
        AppButton {
            visible: root.current !== null
            text: App.tr("snippets-insert", App.revision)
            kind: "primary"
            Layout.alignment: Qt.AlignRight
            onClicked: root.choose()
        }
    }
}
