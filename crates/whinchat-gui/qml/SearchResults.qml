import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The result of the global search across the accounts, in place of the conversation list while
// the field of the sidebar holds more than two characters. `opened` names the message of a hit.
Item {
    id: root
    property string query: ""
    signal opened(string accountId, string convId, string messageId)
    // A contact (the unified list of the people) was chosen: its card opens.
    signal contactRequested(string accountId, string name)

    readonly property var result: Util.parseObject(App.searchJson)
    readonly property var hits: result && result.hits ? result.hits : []
    readonly property bool building: result ? result.building === true : false
    // The contacts whose name holds the query, a few of them; the book is local.
    readonly property var people: query.trim().length > 2 ? Util.parse(Contacts.find(query.trim())).slice(0, 3) : []
    readonly property alias filters: filterBar
    readonly property alias hitView: view

    function focusList() {
        view.forceActiveFocus()
    }
    // The snippet comes escaped with <b> around the matches; screen readers get it as plain text.
    function plain(s) {
        return String(s || "").replace(/<[^>]*>/g, "").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&")
    }
    function run() {
        if (query.trim().length > 2)
            App.search(query.trim(), filterBar.filtersJson)
        else
            App.clearSearch()
    }

    onQueryChanged: debounce.restart()
    onVisibleChanged: {
        if (visible)
            debounce.restart()
        else
            App.clearSearch()
    }
    Connections {
        target: filterBar
        function onFiltersJsonChanged() { debounce.restart() }
    }
    Timer {
        id: debounce
        interval: 200
        onTriggered: root.run()
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: Theme.s2

        SearchFilters {
            id: filterBar
            Layout.fillWidth: true
        }
        Txt {
            text: root.building ? App.tr("search-building", App.revision)
                : root.result === null ? App.tr("search-searching", App.revision)
                : App.trArgs("search-count", JSON.stringify({ n: root.result.total, shown: root.hits.length }), App.revision)
            color: Theme.sidebarMuted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
            Accessible.role: Accessible.StaticText
            Accessible.name: text
        }
        Flow {
            id: peopleRow
            visible: root.people.length > 0
            spacing: Theme.s1
            Layout.fillWidth: true
            Repeater {
                model: root.people
                delegate: Rectangle {
                    id: person
                    required property var modelData
                    implicitWidth: personText.implicitWidth + 2 * Theme.s2
                    implicitHeight: Theme.px(28)
                    radius: Theme.radiusM
                    color: personHover.hovered ? Theme.sidebarHover : "transparent"
                    border.width: 1
                    border.color: Theme.sidebarOutline
                    Accessible.role: Accessible.Button
                    Accessible.name: App.tr("message-show-contact", App.revision) + ": " + modelData.name
                    Accessible.onPressAction: person.open()
                    function open() {
                        const i = modelData.idents.length > 0 ? modelData.idents[0] : null
                        root.contactRequested(i ? i.account : "", i ? i.name : modelData.name)
                    }
                    HoverHandler { id: personHover }
                    TapHandler { onTapped: person.open() }
                    Txt {
                        id: personText
                        anchors.centerIn: parent
                        text: person.modelData.name
                        color: Theme.sidebarText
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                    }
                }
            }
        }
        ListView {
            id: view
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            model: root.hits
            spacing: 2
            keyNavigationEnabled: true
            activeFocusOnTab: true
            boundsBehavior: Flickable.StopAtBounds
            Accessible.role: Accessible.List
            Accessible.name: App.tr("search-results", App.revision)
            ScrollBar.vertical: AppScrollBar { night: true }
            Keys.onReturnPressed: if (currentItem) currentItem.activated()
            Keys.onEnterPressed: if (currentItem) currentItem.activated()

            delegate: Rectangle {
                id: hit
                required property var modelData
                required property int index
                signal activated
                readonly property bool focused: view.activeFocus && ListView.isCurrentItem

                width: ListView.view.width
                height: Math.max(Theme.rowHeight, body.implicitHeight + 2 * Theme.s2)
                radius: Theme.radiusM
                color: hover.hovered ? Theme.sidebarHover : "transparent"
                border.width: focused ? 2 : 0
                border.color: Theme.sidebarFocus
                Accessible.role: Accessible.ListItem
                Accessible.name: modelData.accountName + ", " + modelData.convTitle + ", " + modelData.sender + ", "
                    + Util.shortTime(modelData.sentAtMs) + ": " + root.plain(modelData.snippet)
                Accessible.onPressAction: hit.activated()
                onActivated: root.opened(modelData.accountId, modelData.convId, modelData.messageId)

                HoverHandler { id: hover }
                TapHandler {
                    onTapped: {
                        view.currentIndex = hit.index
                        hit.activated()
                    }
                }
                RowLayout {
                    anchors.fill: parent
                    anchors.margins: Theme.s2
                    spacing: Theme.s2
                    AccountDot {
                        accountColor: hit.modelData.accountColor
                        abbr: hit.modelData.accountAbbr
                        label: hit.modelData.accountName
                        size: Theme.px(18)
                        showAbbr: true
                        night: true
                        Layout.alignment: Qt.AlignTop
                    }
                    ColumnLayout {
                        id: body
                        spacing: 2
                        Layout.fillWidth: true
                        RowLayout {
                            Layout.fillWidth: true
                            Txt {
                                text: hit.modelData.convTitle !== "" ? hit.modelData.convTitle : hit.modelData.accountName
                                color: Theme.sidebarText
                                font.bold: true
                                elide: Text.ElideRight
                                wrapMode: Text.NoWrap
                                Layout.fillWidth: true
                            }
                            Txt {
                                text: Util.shortTime(hit.modelData.sentAtMs)
                                color: Theme.sidebarMuted
                                font.pixelSize: Theme.fontSmall
                                wrapMode: Text.NoWrap
                            }
                        }
                        Txt {
                            text: hit.modelData.snippet
                            textFormat: Text.StyledText
                            color: Theme.sidebarText
                            font.pixelSize: Theme.fontSmall
                            maximumLineCount: 2
                            elide: Text.ElideRight
                            Layout.fillWidth: true
                            Accessible.ignored: true
                        }
                        Txt {
                            text: hit.modelData.fromMe ? App.tr("message-from-me", App.revision) : hit.modelData.sender
                            color: Theme.sidebarMuted
                            font.pixelSize: Theme.fontSmall
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                        }
                    }
                }
            }
        }
        EmptyState {
            visible: view.count === 0 && !root.building && root.result !== null
            night: true
            glyph: "magnifying-glass"
            title: App.tr("search-empty", App.revision)
            hint: App.tr("search-empty-hint", App.revision)
            Layout.fillWidth: true
        }
    }
}
