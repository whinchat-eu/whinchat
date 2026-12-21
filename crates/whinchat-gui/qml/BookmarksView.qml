import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The bookmarks of all accounts: search the notes, tags, titles and kept copies, filter by tag
// or account, jump to the message in its conversation. A message whose text is gone from the
// cache is still found by what the person stored.
AppDialog {
    id: root
    property string tagFilter: ""
    property string accountFilter: ""
    property var items: []
    readonly property alias searchInput: search
    readonly property alias list: view
    readonly property var tags: Util.parse(Quick.tagsJson)
    // The accounts that have a bookmark, for the filter.
    property var accounts: []
    signal openRequested(string accountId, string convId, string messageId)
    signal editRequested(string accountId, string convId, string messageId, string title)

    title: App.tr("bookmarks-title", App.revision)
    preferredWidth: Theme.px(660)

    function reload() {
        items = Util.parse(Quick.bookmarks(search.text, tagFilter, accountFilter))
        // The account filter lists accounts of all bookmarks, not only of the shown ones.
        const seen = {}
        const out = []
        for (const b of Util.parse(Quick.bookmarks("", "", ""))) {
            if (!seen[b.accountId]) {
                seen[b.accountId] = true
                out.push({ id: b.accountId, name: b.accountName, abbr: b.accountAbbr })
            }
        }
        accounts = out
    }
    function show() {
        tagFilter = ""
        accountFilter = ""
        search.clear()
        reload()
        open()
    }
    onTagFilterChanged: reload()
    onAccountFilterChanged: reload()
    onOpened: search.forceActiveFocus()
    Connections {
        target: Quick
        function onRevisionChanged() { if (root.visible) root.reload() }
    }

    InputField {
        id: search
        glyph: "magnifying-glass"
        clearable: true
        Layout.fillWidth: true
        placeholderText: App.tr("bookmarks-search", App.revision)
        Accessible.name: App.tr("bookmarks-search", App.revision)
        onTextChanged: root.reload()
        Keys.onDownPressed: view.forceActiveFocus()
    }
    Flow {
        visible: root.tags.length > 0 || root.accounts.length > 1
        Layout.fillWidth: true
        spacing: Theme.s2
        Repeater {
            model: root.tags
            delegate: ChoiceButton {
                required property string modelData
                label: "#" + modelData
                on: root.tagFilter === modelData
                Accessible.name: App.trArgs("bookmarks-filter-tag", JSON.stringify({ tag: modelData }), App.revision)
                onClicked: root.tagFilter = on ? "" : modelData
            }
        }
        Repeater {
            model: root.accounts.length > 1 ? root.accounts : []
            delegate: ChoiceButton {
                required property var modelData
                label: modelData.abbr !== "" ? modelData.abbr + "  " + modelData.name : modelData.name
                on: root.accountFilter === modelData.id
                Accessible.name: App.trArgs("bookmarks-filter-account", JSON.stringify({ account: modelData.name }), App.revision)
                onClicked: root.accountFilter = on ? "" : modelData.id
            }
        }
    }
    Txt {
        visible: root.items.length === 0
        text: App.tr(search.text !== "" || root.tagFilter !== "" || root.accountFilter !== "" ? "bookmarks-no-match" : "bookmarks-empty", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
    }
    ListView {
        id: view
        visible: root.items.length > 0
        Layout.fillWidth: true
        Layout.preferredHeight: Math.min(contentHeight, Theme.px(400))
        clip: true
        spacing: Theme.s2
        model: root.items
        boundsBehavior: Flickable.StopAtBounds
        ScrollBar.vertical: AppScrollBar {}
        Accessible.role: Accessible.List
        Accessible.name: App.tr("bookmarks-title", App.revision)
        delegate: Rectangle {
            id: row
            required property var modelData
            width: ListView.view.width
            height: col.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.width: 1
            border.color: Theme.line
            Accessible.role: Accessible.ListItem
            Accessible.name: modelData.title + ", " + modelData.accountName
                + (modelData.note !== "" ? ", " + modelData.note : "")
                + (modelData.tag !== "" ? ", " + modelData.tag : "")
            ColumnLayout {
                id: col
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s2
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    AccountDot {
                        accountColor: row.modelData.accountColor
                        abbr: row.modelData.accountAbbr
                        label: row.modelData.accountName
                        size: Theme.px(22)
                        showAbbr: true
                        tip: false
                    }
                    Txt {
                        text: row.modelData.title !== "" ? row.modelData.title : row.modelData.convId
                        font.bold: true
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                    Txt {
                        visible: row.modelData.tag !== ""
                        text: "#" + row.modelData.tag
                        color: Theme.link
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                    }
                }
                Txt {
                    visible: row.modelData.note !== ""
                    text: row.modelData.note
                    Layout.fillWidth: true
                }
                Txt {
                    visible: row.modelData.copy !== null
                    text: (row.modelData.sender ? row.modelData.sender + ": " : "") + (row.modelData.copy || "")
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    maximumLineCount: 3
                    elide: Text.ElideRight
                    Layout.fillWidth: true
                }
                Txt {
                    visible: row.modelData.message !== "" && row.modelData.copy === null
                    text: row.modelData.sentMs > 0
                        ? App.trArgs("bookmarks-reference", JSON.stringify({ time: Qt.formatDateTime(new Date(row.modelData.sentMs), Locale.ShortFormat) }), App.revision)
                        : App.tr("bookmarks-reference-unknown", App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                Flow {
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    AppButton {
                        text: App.tr("bookmarks-open", App.revision)
                        kind: "primary"
                        onClicked: {
                            root.close()
                            root.openRequested(row.modelData.accountId, row.modelData.convId, row.modelData.message)
                        }
                    }
                    AppButton {
                        text: App.tr("bookmarks-edit", App.revision)
                        glyph: "pencil-simple"
                        onClicked: root.editRequested(row.modelData.accountId, row.modelData.convId, row.modelData.message, row.modelData.title)
                    }
                    AppButton {
                        text: App.tr("bookmark-remove", App.revision)
                        glyph: "trash"
                        onClicked: Quick.bookmarkRemove(row.modelData.id)
                    }
                }
            }
        }
    }
}
