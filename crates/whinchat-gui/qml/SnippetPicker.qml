import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Chooses a snippet for the message field of a conversation: type to filter by name, Up and Down
// choose, Enter inserts the text with its placeholders filled in, Escape closes. The text is expanded
// on this computer when it is inserted.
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
    signal chosen(string text)

    function refilter() {
        const q = query.trim().toLowerCase()
        results = all.filter(s => q === "" || s.name.toLowerCase().indexOf(q) >= 0 || Util.fuzzy(q, s.name) >= 0)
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
    function choose(i) {
        if (i < 0 || i >= results.length)
            return
        const text = Quick.expand(results[i].id, accountId, convId)
        close()
        chosen(text)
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
            Layout.fillWidth: true
            onTextChanged: root.query = text
            Keys.onDownPressed: view.incrementCurrentIndex()
            Keys.onUpPressed: view.decrementCurrentIndex()
            onAccepted: root.choose(view.currentIndex)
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
                Accessible.name: modelData.name
                Accessible.description: modelData.text
                Accessible.selected: current
                Accessible.onPressAction: root.choose(index)
                HoverHandler { id: hover }
                TapHandler { onTapped: root.choose(item.index) }
                Column {
                    anchors.fill: parent
                    anchors.leftMargin: Theme.s3
                    anchors.rightMargin: Theme.s3
                    anchors.verticalCenter: parent.verticalCenter
                    Item { width: 1; height: Theme.s1 }
                    Txt {
                        width: parent.width
                        text: item.modelData.name
                        font.bold: true
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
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
    }
}
