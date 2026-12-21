import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The filter bar of the global search (in the sidebar, so night colours): accounts, area,
// people (picked from those the index knows, by account and id), date range (presets or two
// chosen days), attachments (any or one kind), the open conversation and the sender text.
// `filtersJson` is what `App.search` takes (`docs/gui-contract.md`); empty choices mean no
// restriction, and the filters combine with AND.
ColumnLayout {
    id: root
    // The account ids that are chosen; none chosen means all.
    property var accounts: []
    property string area: ""
    // any, day, week, month, year, custom (the two days of the picker)
    property string range: "any"
    // "" none, "any" (with an attachment) or a kind: image, audio, video, document, archive, other.
    property string attachKind: ""
    // The people chosen: [{ id, name, idents: [{ accountId, person }] }]; one entry may be several
    // accounts of one contact.
    property var people: []
    property bool inConversation: false
    property string sender: ""
    property bool expanded: false

    readonly property alias datePicker: picker
    readonly property alias personField: whoField
    readonly property int active: accounts.length + (area !== "" ? 1 : 0) + (range !== "any" ? 1 : 0)
        + people.length + (attachKind !== "" ? 1 : 0) + (inConversation ? 1 : 0) + (sender.trim() !== "" ? 1 : 0)
    readonly property string filtersJson: {
        const days = { day: 1, week: 7, month: 30, year: 365 }[range]
        const custom = range === "custom"
        const idents = []
        for (const p of people)
            for (const i of p.idents)
                idents.push({ accountId: i.accountId, person: i.person })
        return JSON.stringify({
            accounts: accounts,
            area: area,
            people: idents,
            conversation: inConversation && App.currentKey !== ""
                ? { accountId: App.currentAccountId, convId: App.currentConvId } : null,
            sender: sender.trim(),
            fromMs: custom ? picker.fromMs : days ? Date.now() - days * 86400000 : 0,
            toMs: custom ? picker.toMs : 0,
            hasAttachment: attachKind !== "",
            attachmentKind: attachKind !== "" && attachKind !== "any" ? attachKind : ""
        })
    }
    // The people the picker offers for the text in the field: not those chosen already.
    readonly property var offered: {
        if (!whoField.activeFocus && whoField.text.trim() === "")
            return []
        const chosen = people.map(p => p.id)
        return Util.parse(App.searchWho(whoField.text.trim(), JSON.stringify(accounts)))
            .filter(p => chosen.indexOf(p.id) < 0).slice(0, 6)
    }

    function reset() {
        accounts = []
        area = ""
        range = "any"
        picker.clear()
        attachKind = ""
        people = []
        whoField.text = ""
        inConversation = false
        sender = ""
    }
    function addPerson(p) {
        people = people.concat([{ id: p.id, name: p.name, idents: p.idents }])
        whoField.text = ""
    }
    function removePerson(id) {
        people = people.filter(p => p.id !== id)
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
                model: ["any", "day", "week", "month", "year", "custom"]
                delegate: FilterChip {
                    required property string modelData
                    label: App.tr("search-date-" + modelData, App.revision)
                    on: root.range === modelData
                    onToggledTo: v => root.range = v ? modelData : "any"
                }
            }
        }
        DateRangePicker {
            id: picker
            visible: root.range === "custom"
            Layout.fillWidth: true
        }
        Txt {
            text: App.tr("search-filter-people", App.revision)
            color: Theme.sidebarMuted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Flow {
            visible: root.people.length > 0
            spacing: Theme.s1
            Layout.fillWidth: true
            Repeater {
                model: root.people
                delegate: FilterChip {
                    required property var modelData
                    label: modelData.idents.length > 1
                        ? App.trArgs("search-person-merged", JSON.stringify({ name: modelData.name, n: modelData.idents.length }), App.revision)
                        : modelData.name
                    on: true
                    Accessible.description: App.tr("search-person-remove", App.revision)
                    onToggledTo: root.removePerson(modelData.id)
                }
            }
        }
        InputField {
            id: whoField
            night: true
            clearable: true
            placeholderText: App.tr("search-filter-person-find", App.revision)
            Accessible.name: App.tr("search-filter-person-find", App.revision)
            Layout.fillWidth: true
            Keys.onReturnPressed: if (root.offered.length > 0) root.addPerson(root.offered[0])
            Keys.onEscapePressed: event => {
                if (text !== "") { text = ""; event.accepted = true } else { event.accepted = false }
            }
        }
        Flow {
            visible: root.offered.length > 0
            spacing: Theme.s1
            Layout.fillWidth: true
            Repeater {
                model: root.offered
                delegate: FilterChip {
                    required property var modelData
                    label: modelData.idents.length > 1
                        ? App.trArgs("search-person-merged", JSON.stringify({ name: modelData.name, n: modelData.idents.length }), App.revision)
                        : modelData.name
                    dotColor: modelData.idents.length === 1 ? modelData.idents[0].accountColor : "transparent"
                    dotAbbr: modelData.idents.length === 1 ? modelData.idents[0].accountAbbr : ""
                    on: false
                    Accessible.description: modelData.idents.map(i => i.accountName).join(", ")
                    onToggledTo: root.addPerson(modelData)
                }
            }
        }
        Txt {
            text: App.tr("search-filter-attachments", App.revision)
            color: Theme.sidebarMuted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Flow {
            spacing: Theme.s1
            Layout.fillWidth: true
            Repeater {
                model: ["any", "image", "audio", "video", "document", "archive", "other"]
                delegate: FilterChip {
                    required property string modelData
                    label: App.tr(modelData === "any" ? "search-filter-attachment" : "search-attach-" + modelData, App.revision)
                    on: root.attachKind === modelData
                    onToggledTo: v => root.attachKind = v ? modelData : ""
                }
            }
        }
        Flow {
            spacing: Theme.s1
            Layout.fillWidth: true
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
