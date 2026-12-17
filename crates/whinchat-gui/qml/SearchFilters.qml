import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The filter bar of the global search (in the sidebar, so night colours): accounts, area,
// date range, attachments, the open conversation and the sender. `filtersJson` is what
// `App.search` takes (`docs/gui-contract.md`); empty choices mean no restriction.
ColumnLayout {
    id: root
    // The account ids that are chosen; none chosen means all.
    property var accounts: []
    property string area: ""
    // any, day, week, month, year
    property string range: "any"
    property bool attachments: false
    property bool inConversation: false
    property string sender: ""
    property bool expanded: false

    readonly property int active: accounts.length + (area !== "" ? 1 : 0) + (range !== "any" ? 1 : 0)
        + (attachments ? 1 : 0) + (inConversation ? 1 : 0) + (sender.trim() !== "" ? 1 : 0)
    readonly property string filtersJson: {
        const days = { day: 1, week: 7, month: 30, year: 365 }[range]
        return JSON.stringify({
            accounts: accounts,
            area: area,
            conversation: inConversation && App.currentKey !== ""
                ? { accountId: App.currentAccountId, convId: App.currentConvId } : null,
            sender: sender.trim(),
            fromMs: days ? Date.now() - days * 86400000 : 0,
            toMs: 0,
            hasAttachment: attachments
        })
    }

    function reset() {
        accounts = []
        area = ""
        range = "any"
        attachments = false
        inConversation = false
        sender = ""
    }
    function toggleAccount(id, on) {
        accounts = on ? accounts.concat([id]) : accounts.filter(a => a !== id)
    }

    spacing: Theme.s2

    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.s2
        AppButton {
            night: true
            text: root.active > 0
                ? App.trArgs("search-filters-active", JSON.stringify({ n: root.active }), App.revision)
                : App.tr("search-filters", App.revision)
            Accessible.name: text
            Accessible.description: App.tr(root.expanded ? "search-filters-hide" : "search-filters-show", App.revision)
            onClicked: root.expanded = !root.expanded
        }
        AppButton {
            visible: root.active > 0
            night: true
            kind: "ghost"
            text: App.tr("search-filters-reset", App.revision)
            onClicked: root.reset()
        }
        Item { Layout.fillWidth: true }
    }

    ColumnLayout {
        visible: root.expanded
        Layout.fillWidth: true
        spacing: Theme.s2

        Txt {
            visible: AccountsModel.rowCount() > 1
            text: App.tr("search-filter-accounts", App.revision)
            color: Theme.sidebarMuted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Flow {
            visible: AccountsModel.rowCount() > 1
            spacing: Theme.s1
            Layout.fillWidth: true
            Repeater {
                model: AccountsModel
                delegate: FilterChip {
                    required property var model
                    label: model.label
                    dotColor: model.color
                    dotAbbr: model.abbr
                    on: root.accounts.indexOf(model.accountId) >= 0
                    onToggledTo: v => root.toggleAccount(model.accountId, v)
                }
            }
        }
        Txt {
            visible: AreasModel.rowCount() > 0
            text: App.tr("search-filter-area", App.revision)
            color: Theme.sidebarMuted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Flow {
            visible: AreasModel.rowCount() > 0
            spacing: Theme.s1
            Layout.fillWidth: true
            Repeater {
                model: AreasModel
                delegate: FilterChip {
                    required property var model
                    label: model.name
                    on: root.area === model.areaId
                    onToggledTo: v => root.area = v ? model.areaId : ""
                }
            }
        }
        Txt {
            text: App.tr("search-filter-date", App.revision)
            color: Theme.sidebarMuted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Flow {
            spacing: Theme.s1
            Layout.fillWidth: true
            Repeater {
                model: ["any", "day", "week", "month", "year"]
                delegate: FilterChip {
                    required property string modelData
                    label: App.tr("search-date-" + modelData, App.revision)
                    on: root.range === modelData
                    onToggledTo: v => root.range = v ? modelData : "any"
                }
            }
        }
        Flow {
            spacing: Theme.s1
            Layout.fillWidth: true
            FilterChip {
                label: App.tr("search-filter-attachment", App.revision)
                on: root.attachments
                onToggledTo: v => root.attachments = v
            }
            FilterChip {
                visible: App.currentKey !== ""
                label: App.tr("search-filter-conversation", App.revision)
                on: root.inConversation
                onToggledTo: v => root.inConversation = v
            }
        }
        InputField {
            night: true
            clearable: true
            placeholderText: App.tr("search-filter-sender", App.revision)
            Accessible.name: App.tr("search-filter-sender", App.revision)
            Layout.fillWidth: true
            text: root.sender
            onTextEdited: root.sender = text
        }
    }
}
