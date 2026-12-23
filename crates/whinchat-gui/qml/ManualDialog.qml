import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The user manual, built into the program (docs/manual.md and its translations, core/manual.rs):
// the contents on the left (above the text in a narrow window), the text of a section, and a
// search that marks every hit. Keys: Enter in the search field goes to the next hit, Shift+Enter
// (or F3 and Shift+F3) to the one before, Down to the contents; Up and Down in the contents pick a
// section, Enter or Right goes to its text; Ctrl+F comes back to the search; Esc closes. Nothing is
// loaded from the disk or the network.
Popup {
    id: root
    objectName: "manualDialog"
    readonly property string title: App.tr("manual-title", App.revision)
    property string query: ""
    property var sections: []
    property int current: 0
    // The block of the hit that was jumped to, in the current section (-1: none).
    property int hitBlock: -1
    readonly property bool searching: query.trim().length >= 2
    readonly property var shown: {
        const out = []
        for (let i = 0; i < sections.length; i++)
            if (!searching || sections[i].hits > 0)
                out.push(i)
        return out
    }
    readonly property int totalHits: sections.reduce((n, s) => n + s.hits, 0)
    readonly property bool narrow: width < Theme.px(600)
    readonly property alias field: field
    readonly property alias contents: toc
    readonly property alias reader: flick

    function reload() {
        sections = Util.parse(App.manual(query, String(Theme.accent), String(Theme.accentText)))
        if (current >= sections.length)
            current = 0
        hitBlock = -1
        // The first hit is chosen and scrolled into view while typing. Computed here, not read
        // from the bindings: they may not have seen the new query yet.
        if (query.trim().length >= 2)
            nextHit(1)
    }
    function show(section) {
        current = Math.max(0, Math.min(section, sections.length - 1))
        hitBlock = -1
        flick.contentY = 0
    }
    // The next (or, with -1, the previous) block with a hit, across sections, wrapping round.
    function nextHit(dir) {
        if (query.trim().length < 2)
            return
        const flat = []
        for (let s = 0; s < sections.length; s++)
            for (let b = 0; b < sections[s].blocks.length; b++)
                if (sections[s].blocks[b].hits > 0)
                    flat.push({ s: s, b: b })
        if (flat.length === 0)
            return
        let at = -1
        for (let i = 0; i < flat.length; i++)
            if (flat[i].s === current && flat[i].b === hitBlock)
                at = i
        let next
        if (at >= 0)
            next = (at + dir + flat.length) % flat.length
        else {
            // From the start of the current section: the first hit at or after it (or the last before it).
            next = dir > 0 ? flat.findIndex(h => h.s >= current) : flat.length - 1 - flat.slice().reverse().findIndex(h => h.s < current)
            if (next < 0 || next >= flat.length)
                next = dir > 0 ? 0 : flat.length - 1
        }
        current = flat[next].s
        hitBlock = flat[next].b
        // After the blocks of the section are made and laid out.
        scrollLater.restart()
    }
    function scrollToHit() {
        const it = blocks.itemAt(hitBlock)
        if (!it)
            return
        column.forceLayout()
        const y = it.mapToItem(column, 0, 0).y
        flick.contentY = Math.max(0, Math.min(y - Theme.s3, flick.contentHeight - flick.height))
    }
    function scrollBy(dy) {
        flick.contentY = Math.max(0, Math.min(flick.contentY + dy, Math.max(0, flick.contentHeight - flick.height)))
    }

    onQueryChanged: reload()
    Timer {
        id: scrollLater
        interval: 30
        onTriggered: root.scrollToHit()
    }
    onOpened: {
        reload()
        field.forceActiveFocus()
        field.selectAll()
    }
    Connections {
        target: App
        function onRevisionChanged() { if (root.visible) root.reload() }
    }

    modal: true
    focus: true
    anchors.centerIn: Overlay.overlay
    width: Math.min(Theme.px(900), (Overlay.overlay ? Overlay.overlay.width : 800) - 2 * Theme.s4)
    height: Math.min(Theme.px(760), (Overlay.overlay ? Overlay.overlay.height : 600) - 2 * Theme.s4)
    padding: root.narrow ? Theme.s3 : Theme.s5
    closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutside

    Overlay.modal: Rectangle { color: Theme.scrim }
    background: Rectangle {
        radius: Theme.radiusL
        color: Theme.panel
        border.width: Theme.highContrast ? 2 : 1
        border.color: Theme.highContrast ? Theme.outline : Theme.line
    }

    contentItem: ColumnLayout {
        spacing: Theme.s2
        Accessible.role: Accessible.Dialog
        Accessible.name: root.title
        Keys.onPressed: event => {
            if (event.key === Qt.Key_F && (event.modifiers & Qt.ControlModifier)) {
                field.forceActiveFocus()
                field.selectAll()
                event.accepted = true
            } else if (event.key === Qt.Key_F3) {
                root.nextHit(event.modifiers & Qt.ShiftModifier ? -1 : 1)
                event.accepted = true
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Txt {
                text: root.title
                font.bold: true
                font.pixelSize: Theme.fontLarge
                elide: Text.ElideRight
                wrapMode: Text.NoWrap
                Layout.fillWidth: true
                Accessible.role: Accessible.Heading
                Accessible.name: text
            }
            IconButton {
                objectName: "manualClose"
                glyph: "x"
                tip: App.tr("dialog-close", App.revision)
                onClicked: root.close()
            }
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.s1
            InputField {
                id: field
                objectName: "manualSearch"
                glyph: "magnifying-glass"
                clearable: true
                placeholderText: App.tr("manual-search", App.revision)
                Accessible.name: App.tr("manual-search", App.revision)
                Accessible.description: App.tr("manual-search-hint", App.revision)
                Layout.fillWidth: true
                maximumLength: 64
                onTextChanged: root.query = text
                Keys.onDownPressed: toc.forceActiveFocus()
                Keys.onReturnPressed: event => root.nextHit(event.modifiers & Qt.ShiftModifier ? -1 : 1)
                Keys.onEnterPressed: event => root.nextHit(event.modifiers & Qt.ShiftModifier ? -1 : 1)
            }
            IconButton {
                objectName: "manualPrev"
                glyph: "caret-left"
                tip: App.tr("manual-prev", App.revision)
                enabled: root.searching && root.totalHits > 0
                onClicked: root.nextHit(-1)
            }
            IconButton {
                objectName: "manualNext"
                glyph: "caret-right"
                tip: App.tr("manual-next", App.revision)
                enabled: root.searching && root.totalHits > 0
                onClicked: root.nextHit(1)
            }
        }
        Txt {
            objectName: "manualCount"
            visible: root.searching
            text: root.totalHits === 0 ? App.tr("manual-no-hits", App.revision)
                : App.trArgs("manual-hits", JSON.stringify({ n: root.totalHits }), App.revision) + " "
                  + App.trArgs("manual-in-sections", JSON.stringify({ sections: root.shown.length }), App.revision)
            color: root.totalHits === 0 ? Theme.warn : Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
            Accessible.role: Accessible.StaticText
            Accessible.name: text
        }
        GridLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            columns: root.narrow ? 1 : 2
            rowSpacing: Theme.s2
            columnSpacing: Theme.s4

            ListView {
                id: toc
                objectName: "manualContents"
                Layout.preferredWidth: root.narrow ? -1 : Theme.px(230)
                Layout.fillWidth: root.narrow
                Layout.fillHeight: !root.narrow
                Layout.preferredHeight: root.narrow ? Math.min(contentHeight, Theme.px(36) * 3 + 4) : -1
                clip: true
                spacing: 2
                model: root.shown
                currentIndex: root.shown.indexOf(root.current)
                activeFocusOnTab: true
                keyNavigationEnabled: false
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: AppScrollBar {}
                Accessible.role: Accessible.List
                Accessible.name: App.tr("manual-contents", App.revision)
                Keys.onUpPressed: if (currentIndex > 0) root.show(root.shown[currentIndex - 1])
                Keys.onDownPressed: if (currentIndex < count - 1) root.show(root.shown[currentIndex + 1])
                Keys.onReturnPressed: flick.forceActiveFocus()
                Keys.onEnterPressed: flick.forceActiveFocus()
                Keys.onRightPressed: flick.forceActiveFocus()
                onCurrentIndexChanged: positionViewAtIndex(Math.max(0, currentIndex), ListView.Contain)
                delegate: Rectangle {
                    id: entry
                    required property int modelData
                    required property int index
                    readonly property var section: root.sections[modelData] || ({ title: "", head: "", hits: 0 })
                    readonly property bool selected: modelData === root.current
                    objectName: "manualEntry"
                    width: ListView.view.width
                    implicitHeight: Math.max(Theme.px(36), label.implicitHeight + Theme.s2)
                    radius: Theme.radiusM
                    color: selected ? Theme.hover : entryMouse.containsMouse ? Theme.hover : "transparent"
                    border.width: selected && toc.activeFocus ? 2 : 0
                    border.color: Theme.focus
                    Accessible.role: Accessible.ListItem
                    Accessible.name: section.title + (root.searching ? ", " + App.trArgs("manual-hits", JSON.stringify({ n: section.hits }), App.revision) : "")
                    Accessible.selected: selected
                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: Theme.s2
                        anchors.rightMargin: Theme.s2
                        spacing: Theme.s1
                        Txt {
                            id: label
                            text: entry.section.head
                            textFormat: Text.RichText
                            font.bold: entry.selected
                            Layout.fillWidth: true
                            Accessible.ignored: true
                        }
                        Txt {
                            visible: root.searching
                            text: String(entry.section.hits)
                            color: Theme.muted
                            font.pixelSize: Theme.fontSmall
                            Accessible.ignored: true
                        }
                    }
                    MouseArea {
                        id: entryMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        onClicked: {
                            root.show(entry.modelData)
                            toc.forceActiveFocus()
                        }
                    }
                }
            }

            Flickable {
                id: flick
                objectName: "manualText"
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.minimumHeight: Theme.px(120)
                contentWidth: width
                contentHeight: column.implicitHeight
                clip: true
                activeFocusOnTab: true
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: AppScrollBar {}
                Accessible.role: Accessible.Document
                Accessible.name: (root.sections[root.current] || { title: "" }).title
                Keys.onUpPressed: root.scrollBy(-Theme.px(40))
                Keys.onDownPressed: root.scrollBy(Theme.px(40))
                Keys.onLeftPressed: toc.forceActiveFocus()
                Keys.onPressed: event => {
                    if (event.key === Qt.Key_PageDown || event.key === Qt.Key_Space) { root.scrollBy(flick.height - Theme.px(40)); event.accepted = true }
                    else if (event.key === Qt.Key_PageUp) { root.scrollBy(-(flick.height - Theme.px(40))); event.accepted = true }
                    else if (event.key === Qt.Key_Home) { flick.contentY = 0; event.accepted = true }
                    else if (event.key === Qt.Key_End) { root.scrollBy(flick.contentHeight); event.accepted = true }
                }
                Rectangle {
                    anchors.fill: parent
                    visible: flick.activeFocus
                    color: "transparent"
                    border.width: 2
                    border.color: Theme.focus
                    radius: Theme.radiusM
                    z: 1
                    parent: flick
                }
                ColumnLayout {
                    id: column
                    width: flick.width - Theme.s3
                    x: Theme.s1
                    spacing: Theme.s2
                    Txt {
                        objectName: "manualHeading"
                        text: (root.sections[root.current] || { head: "" }).head
                        textFormat: Text.RichText
                        font.bold: true
                        font.pixelSize: Theme.fontLarge
                        Layout.fillWidth: true
                        Layout.topMargin: Theme.s1
                        Accessible.role: Accessible.Heading
                        Accessible.name: (root.sections[root.current] || { title: "" }).title
                    }
                    Repeater {
                        id: blocks
                        model: (root.sections[root.current] || { blocks: [] }).blocks
                        delegate: Rectangle {
                            required property var modelData
                            required property int index
                            objectName: "manualBlock"
                            Layout.fillWidth: true
                            implicitHeight: blockText.implicitHeight + Theme.s1 * 2
                            radius: Theme.radiusM
                            color: index === root.hitBlock ? Theme.hover : "transparent"
                            Accessible.role: Accessible.Paragraph
                            Accessible.name: modelData.plain
                            Txt {
                                id: blockText
                                x: Theme.s1
                                y: Theme.s1
                                width: parent.width - Theme.s1 * 2
                                text: modelData.html
                                textFormat: Text.RichText
                                Accessible.ignored: true
                            }
                        }
                    }
                }
            }
        }
    }
}
