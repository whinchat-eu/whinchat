import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The result of the global search across the accounts, in place of the conversation list while
// the field of the sidebar holds more than two characters. `opened` names the message of a hit.
Item {
    id: root
    // Whatever is left over in a very low pane never runs over the accounts row below.
    clip: true
    property string query: ""
    signal opened(string accountId, string convId, string messageId)
    // A contact (the unified list of the people) was chosen: its card opens.
    signal contactRequested(string accountId, string name)
    // A conversation whose title matches was chosen (loaded, or found by the service).
    signal conversationChosen(string accountId, string convId)

    readonly property var result: Util.parseObject(App.searchJson)
    readonly property var hits: result && result.hits ? result.hits : []
    readonly property bool building: result ? result.building === true : false
    // The contacts whose name holds the query, a few of them; the book is local.
    readonly property var people: query.trim().length > 2 ? Util.parse(Contacts.find(query.trim())).slice(0, 3) : []
    // The conversations whose title matches: the loaded ones, and on demand what the services
    // of the accounts find among all of them (`convSearchJson`, docs/gui-contract.md).
    readonly property var convResult: Util.parseObject(App.convSearchJson)
    readonly property var convHits: convResult && convResult.hits ? convResult.hits : []
    readonly property bool convAsked: convResult ? convResult.asked === true : false
    readonly property bool convRunning: convResult ? convResult.running === true : false
    readonly property bool convServer: convResult ? convResult.server === true : false
    // A service had more hits than it gave: the person should type more of the name.
    readonly property bool convNarrow: convResult ? convResult.narrow === true : false
    // The accounts whose service search failed: an error, not "no hits".
    readonly property var convFailed: convResult && convResult.failed ? convResult.failed : []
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

        // An open filter bar taller than a low pane scrolls instead of running over the rows below.
        Flickable {
            id: filterScroll
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(filterBar.implicitHeight, root.height * 0.6)
            contentWidth: width
            contentHeight: filterBar.implicitHeight
            clip: true
            boundsBehavior: Flickable.StopAtBounds
            ScrollBar.vertical: AppScrollBar {}
            // The field the keyboard reaches is scrolled into sight.
            readonly property Item focused: Window.activeFocusItem
            onFocusedChanged: {
                let p = focused
                while (p && p !== filterBar)
                    p = p.parent
                if (!p)
                    return
                const y = focused.mapToItem(filterBar, 0, 0).y
                if (y < contentY)
                    contentY = y
                else if (y + focused.height > contentY + height)
                    contentY = Math.min(y + focused.height - height, contentHeight - height)
            }
            SearchFilters {
                id: filterBar
                width: filterScroll.width
            }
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
        ColumnLayout {
            id: convSection
            visible: root.convHits.length > 0 || root.convServer
            spacing: 2
            Layout.fillWidth: true
            Layout.fillHeight: true
            Txt {
                text: App.tr("search-conversations", App.revision)
                color: Theme.sidebarMuted
                font.pixelSize: Theme.fontSmall
                font.bold: true
                Layout.fillWidth: true
                Accessible.role: Accessible.Heading
                Accessible.name: text
            }
            // At most six rows high, and at most a third of a low pane: the message hits below keep
            // their room.
            ListView {
                id: convView
                model: root.convHits
                clip: true
                spacing: 2
                interactive: contentHeight > height
                boundsBehavior: Flickable.StopAtBounds
                Layout.fillWidth: true
                // Filling, so that the layout may shrink it down to one row when the pane is short.
                Layout.fillHeight: true
                Layout.maximumHeight: Math.min(contentHeight, 6 * (Theme.px(32) + 2),
                                               Math.max(2 * (Theme.px(32) + 2), root.height / 3))
                Layout.preferredHeight: Layout.maximumHeight
                Layout.minimumHeight: Math.min(contentHeight, Theme.px(32) + 2)
                ScrollBar.vertical: AppScrollBar { night: true }
                delegate: Rectangle {
                    id: convHit
                    required property var modelData
                    width: ListView.view.width
                    height: Theme.px(32)
                    radius: Theme.radiusM
                    color: convHover.hovered ? Theme.sidebarHover : "transparent"
                    border.width: activeFocus ? 2 : 0
                    border.color: Theme.sidebarFocus
                    activeFocusOnTab: true
                    Accessible.role: Accessible.Button
                    Accessible.name: modelData.accountName + ", " + modelData.title
                        + (modelData.fromServer ? ", " + App.tr("search-conversations-found", App.revision) : "")
                    Accessible.onPressAction: convHit.open()
                    Keys.onReturnPressed: convHit.open()
                    Keys.onEnterPressed: convHit.open()
                    function open() {
                        root.conversationChosen(modelData.accountId, modelData.convId)
                    }
                    HoverHandler { id: convHover }
                    TapHandler { onTapped: convHit.open() }
                    RowLayout {
                        anchors.fill: parent
                        anchors.leftMargin: Theme.s2
                        anchors.rightMargin: Theme.s2
                        spacing: Theme.s2
                        AccountDot {
                            accountColor: convHit.modelData.accountColor
                            abbr: convHit.modelData.accountAbbr
                            label: convHit.modelData.accountName
                            size: Theme.px(18)
                            showAbbr: true
                            night: true
                        }
                        Txt {
                            text: convHit.modelData.title
                            color: Theme.sidebarText
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                        }
                        Txt {
                            visible: convHit.modelData.fromServer === true
                            text: App.tr("search-conversations-found", App.revision)
                            color: Theme.sidebarMuted
                            font.pixelSize: Theme.fontSmall
                            wrapMode: Text.NoWrap
                        }
                    }
                }
            }
            // Asks the services for the titles that are not loaded: only when the person says so.
            AppButton {
                objectName: "searchServerButton"
                visible: root.convServer && (!root.convAsked || (!root.convRunning && root.convFailed.length > 0))
                kind: "ghost"
                night: true
                glyph: "magnifying-glass"
                text: App.tr("search-conversations-server", App.revision)
                Accessible.name: text
                Layout.fillWidth: true
                onClicked: App.searchConversationsOnServer(root.query.trim())
            }
            Txt {
                visible: root.convAsked
                text: root.convRunning ? App.tr("search-conversations-running", App.revision)
                    : root.convFailed.length > 0
                    ? App.trArgs("search-conversations-failed", JSON.stringify({ accounts: root.convFailed.join(", ") }), App.revision)
                    : root.convNarrow ? App.tr("search-conversations-narrow", App.revision)
                    : root.convHits.some(h => h.fromServer) ? ""
                    : App.tr("search-conversations-none", App.revision)
                color: Theme.sidebarMuted
                font.pixelSize: Theme.fontSmall
                Layout.fillWidth: true
                Accessible.role: Accessible.StaticText
                Accessible.name: text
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
            visible: view.count === 0 && !root.building && root.result !== null && root.convHits.length === 0
            night: true
            glyph: "magnifying-glass"
            title: App.tr("search-empty", App.revision)
            hint: App.tr("search-empty-hint", App.revision)
            Layout.fillWidth: true
        }
    }
}
