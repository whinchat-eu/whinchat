import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The contacts of all accounts as one list. A person of several accounts is one contact only when
// the person says so: "Merge with ..." or a suggestion that is accepted. Nothing is merged by
// itself, an unmerge gives every account back as it was, and the book stays on this device
// (docs/contacts-focus.md). "Open conversation" goes to the conversation of one account.
AppDialog {
    id: root
    title: App.tr("contacts-title", App.revision)
    preferredWidth: Theme.px(940)

    // "people" or "suggestions"
    property string tab: "people"
    property string selectedId: ""
    // The first identity of the selection: the id of an entry changes when it is kept or merged.
    property string selectedKey: ""
    property string query: ""
    // The list asks for the person to merge the selection with.
    property bool picking: false
    signal conversationRequested(string accountId, string convId)

    readonly property var data: Util.parseObject(Contacts.json) || ({ entries: [], suggestions: [], dismissed: 0, status: "" })
    readonly property var entries: data.entries || []
    readonly property var suggestions: data.suggestions || []
    readonly property var shown: filtered(entries, query)
    readonly property var current: entries.find(e => e.id === selectedId)
        || entries.find(e => e.idents.some(i => keyOf(i) === selectedKey)) || null
    readonly property var alarm: Util.parseObject(Focus.alarmJson) || ({ contacts: [], senders: [] })
    readonly property alias list: peopleList
    readonly property alias suggestionList: suggestionView

    function keyOf(ident) { return ident.account + "|" + ident.person }
    function filtered(list, text) {
        const q = text.trim().toLowerCase()
        if (q === "")
            return list
        return list.filter(e => e.name.toLowerCase().indexOf(q) >= 0
            || e.idents.some(i => i.name.toLowerCase().indexOf(q) >= 0))
    }
    function entryById(id) { return entries.find(e => e.id === id) || null }
    function select(entry) {
        selectedId = entry ? entry.id : ""
        selectedKey = entry && entry.idents.length > 0 ? keyOf(entry.idents[0]) : ""
    }
    // Opens the contact of a writer of an account (the message menu); the list when there is none.
    function openFor(accountId, name, senderId) {
        tab = "people"
        query = ""
        open()
        const c = Util.parseObject(Contacts.card(accountId, name, senderId))
        select(c ? entryById(c.id) || c : null)
    }
    function nameOf(id) {
        const e = entryById(id)
        return e ? e.name : id
    }
    function accountsOf(entry) {
        const seen = []
        for (const i of entry.idents) {
            const label = i.accountLabel || i.account
            if (seen.indexOf(label) < 0)
                seen.push(label)
        }
        return seen.join(", ")
    }
    function isAlarmSender(ident) {
        return alarm.senders.some(s => s.account === ident.account && s.person === ident.person)
    }
    function whyText(why) { return App.tr("contacts-why-" + why, App.revision) }

    onOpened: {
        Contacts.activate(true)
        search.forceActiveFocus()
    }
    onClosed: {
        Contacts.activate(false)
        picking = false
    }

    Txt {
        visible: root.data.status === "memory"
        text: App.tr("contacts-memory", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("contacts-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    RowLayout {
        spacing: Theme.s2
        ChoiceButton {
            label: App.tr("contacts-tab-people", App.revision)
            on: root.tab === "people"
            onClicked: root.tab = "people"
        }
        ChoiceButton {
            label: App.trArgs("contacts-tab-suggestions", JSON.stringify({ n: root.suggestions.length }), App.revision)
            on: root.tab === "suggestions"
            onClicked: root.tab = "suggestions"
        }
    }

    // ---- the people ----
    RowLayout {
        visible: root.tab === "people"
        spacing: Theme.s4
        Layout.fillWidth: true
        Layout.preferredHeight: Theme.px(420)

        ColumnLayout {
            Layout.preferredWidth: Theme.px(320)
            Layout.fillHeight: true
            spacing: Theme.s2
            InputField {
                id: search
                glyph: "magnifying-glass"
                clearable: true
                placeholderText: App.tr("contacts-search", App.revision)
                Accessible.name: App.tr("contacts-search", App.revision)
                Layout.fillWidth: true
                onTextChanged: root.query = text
                Keys.onDownPressed: peopleList.forceActiveFocus()
            }
            Rectangle {
                visible: root.picking
                Layout.fillWidth: true
                implicitHeight: pick.implicitHeight + 2 * Theme.s2
                radius: Theme.radiusM
                color: Theme.card
                border.color: Theme.accent
                RowLayout {
                    id: pick
                    anchors.fill: parent
                    anchors.margins: Theme.s2
                    Txt {
                        text: App.trArgs("contacts-pick", JSON.stringify({ name: root.current ? root.current.name : "" }), App.revision)
                        Layout.fillWidth: true
                    }
                    AppButton {
                        text: App.tr("contacts-pick-cancel", App.revision)
                        onClicked: root.picking = false
                    }
                }
            }
            ListView {
                id: peopleList
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                model: root.shown
                spacing: Theme.s1
                boundsBehavior: Flickable.StopAtBounds
                activeFocusOnTab: true
                ScrollBar.vertical: AppScrollBar {}
                Accessible.role: Accessible.List
                Accessible.name: App.tr("contacts-title", App.revision)
                delegate: Rectangle {
                    id: row
                    required property var modelData
                    readonly property bool on: root.current !== null && root.current.id === modelData.id
                    width: ListView.view.width
                    height: Theme.px(56)
                    radius: Theme.radiusM
                    color: on ? Theme.press : mouse.containsMouse ? Theme.hover : "transparent"
                    border.width: 0
                    Accessible.role: Accessible.ListItem
                    Accessible.name: modelData.name + ", " + root.accountsOf(modelData)
                    Accessible.selected: on
                    RowLayout {
                        anchors.fill: parent
                        anchors.margins: Theme.s2
                        spacing: Theme.s3
                        ContactAvatar {
                            name: row.modelData.name
                            choice: row.modelData.avatar
                            size: Theme.px(36)
                        }
                        ColumnLayout {
                            spacing: 0
                            Layout.fillWidth: true
                            Txt {
                                text: row.modelData.name
                                font.bold: row.modelData.saved
                                elide: Text.ElideRight
                                wrapMode: Text.NoWrap
                                Layout.fillWidth: true
                            }
                            Txt {
                                text: root.accountsOf(row.modelData)
                                color: Theme.muted
                                font.pixelSize: Theme.fontSmall
                                elide: Text.ElideRight
                                wrapMode: Text.NoWrap
                                Layout.fillWidth: true
                            }
                        }
                        Txt {
                            visible: row.modelData.merged === true
                            text: row.modelData.idents.length
                            color: Theme.muted
                            font.pixelSize: Theme.fontSmall
                        }
                    }
                    MouseArea {
                        id: mouse
                        anchors.fill: parent
                        hoverEnabled: true
                        onClicked: {
                            if (root.picking && root.current && root.current.id !== row.modelData.id) {
                                Contacts.merge(root.current.id, row.modelData.id)
                                root.picking = false
                            } else {
                                root.select(row.modelData)
                            }
                        }
                    }
                }
                Txt {
                    visible: peopleList.count === 0
                    anchors.centerIn: parent
                    text: App.tr("contacts-empty", App.revision)
                    color: Theme.muted
                }
            }
        }

        // The selected contact.
        ScrollView {
            id: detailScroll
            Layout.fillWidth: true
            Layout.fillHeight: true
            contentWidth: availableWidth
            clip: true
            ScrollBar.vertical: AppScrollBar {}
            ColumnLayout {
                id: detail
                width: detailScroll.availableWidth - Theme.s3
                spacing: Theme.s3
                Txt {
                    visible: root.current === null
                    text: App.tr("contacts-select", App.revision)
                    color: Theme.muted
                    Layout.fillWidth: true
                }
                ColumnLayout {
                    visible: root.current !== null
                    spacing: Theme.s3
                    Layout.fillWidth: true
                    RowLayout {
                        spacing: Theme.s3
                        ContactAvatar {
                            name: root.current ? root.current.name : ""
                            choice: root.current ? root.current.avatar : ""
                            size: Theme.px(56)
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: Theme.s1
                            Txt {
                                text: App.tr("contacts-name", App.revision)
                                color: Theme.muted
                                font.pixelSize: Theme.fontSmall
                            }
                            CommitField {
                                id: nameField
                                Layout.fillWidth: true
                                value: root.current ? root.current.name : ""
                                Accessible.name: App.tr("contacts-name", App.revision)
                                onCommitted: t => Contacts.rename(root.current.id, t)
                            }
                        }
                    }
                    Flow {
                        Layout.fillWidth: true
                        spacing: Theme.s2
                        Txt {
                            text: App.tr("contacts-color", App.revision)
                            color: Theme.muted
                        }
                        Repeater {
                            model: ["", "blue", "green", "orange", "pink", "purple", "teal", "red", "gray"]
                            delegate: Rectangle {
                                id: dot
                                required property string modelData
                                readonly property bool on: root.current !== null && root.current.avatar === modelData
                                width: Theme.px(24)
                                height: width
                                radius: width / 2
                                color: avatar.fill
                                border.width: on || dotArea.activeFocus ? 3 : 1
                                border.color: on || dotArea.activeFocus ? Theme.focus : Theme.outline
                                Accessible.role: Accessible.RadioButton
                                Accessible.name: App.tr("contacts-color-" + (modelData === "" ? "auto" : modelData), App.revision)
                                Accessible.checked: on
                                ContactAvatar { id: avatar; visible: false; name: root.current ? root.current.name : ""; choice: dot.modelData }
                                MouseArea {
                                    id: dotArea
                                    anchors.fill: parent
                                    activeFocusOnTab: true
                                    Keys.onSpacePressed: clicked(null)
                                    onClicked: Contacts.setAvatar(root.current.id, dot.modelData)
                                }
                            }
                        }
                    }
                    Txt {
                        text: App.tr("contacts-notes", App.revision)
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                    }
                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: Theme.px(88)
                        radius: Theme.radiusM
                        color: Theme.card
                        border.color: notes.activeFocus ? Theme.focus : Theme.outline
                        border.width: notes.activeFocus ? 2 : 1
                        TextArea {
                            id: notes
                            anchors.fill: parent
                            anchors.margins: Theme.s1
                            wrapMode: TextEdit.Wrap
                            color: Theme.text
                            font.pixelSize: Theme.fontBody
                            Accessible.name: App.tr("contacts-notes", App.revision)
                            Binding on text {
                                value: root.current ? root.current.notes : ""
                                when: !notes.activeFocus
                            }
                            onEditingFinished: if (root.current && text !== root.current.notes)
                                Contacts.setNotes(root.current.id, text)
                        }
                    }
                    Txt {
                        text: App.tr("contacts-accounts", App.revision)
                        font.bold: true
                        Accessible.role: Accessible.Heading
                    }
                    Repeater {
                        model: root.current ? root.current.idents : []
                        delegate: Rectangle {
                            id: ident
                            required property int index
                            required property var modelData
                            Layout.fillWidth: true
                            implicitHeight: identCol.implicitHeight + 2 * Theme.s2
                            radius: Theme.radiusM
                            color: Theme.card
                            border.color: Theme.line
                            ColumnLayout {
                                id: identCol
                                anchors.fill: parent
                                anchors.margins: Theme.s2
                                spacing: Theme.s2
                                RowLayout {
                                    spacing: Theme.s2
                                    AccountDot {
                                        accountColor: ident.modelData.accountColor || Theme.muted
                                        abbr: ident.modelData.accountAbbr || ""
                                        label: ident.modelData.accountLabel || ""
                                        size: Theme.px(22)
                                        showAbbr: true
                                    }
                                    ColumnLayout {
                                        spacing: 0
                                        Layout.fillWidth: true
                                        Txt {
                                            text: ident.modelData.name
                                            font.bold: true
                                            elide: Text.ElideRight
                                            wrapMode: Text.NoWrap
                                            Layout.fillWidth: true
                                        }
                                        Txt {
                                            text: (ident.modelData.accountLabel || ident.modelData.account)
                                                + (ident.modelData.detail ? " · " + ident.modelData.detail : "")
                                            color: Theme.muted
                                            font.pixelSize: Theme.fontSmall
                                            elide: Text.ElideRight
                                            wrapMode: Text.NoWrap
                                            Layout.fillWidth: true
                                        }
                                    }
                                    AppButton {
                                        visible: root.current !== null && root.current.idents.length > 1
                                        text: App.tr("contacts-unmerge", App.revision)
                                        onClicked: Contacts.unmerge(root.current.id, ident.index)
                                    }
                                }
                                Flow {
                                    Layout.fillWidth: true
                                    spacing: Theme.s2
                                    Repeater {
                                        model: ident.modelData.convs
                                        delegate: AppButton {
                                            required property var modelData
                                            text: App.trArgs("contacts-open-conversation", JSON.stringify({ title: modelData.title }), App.revision)
                                            onClicked: {
                                                root.conversationRequested(ident.modelData.account, modelData.id)
                                                root.close()
                                            }
                                        }
                                    }
                                    Txt {
                                        visible: ident.modelData.convs.length === 0
                                        text: App.tr("contacts-no-conversation", App.revision)
                                        color: Theme.muted
                                        font.pixelSize: Theme.fontSmall
                                    }
                                }
                                SwitchRow {
                                    Layout.fillWidth: true
                                    label: App.tr("contacts-alarm-sender", App.revision)
                                    hint: App.tr("contacts-alarm-sender-hint", App.revision)
                                    value: root.isAlarmSender(ident.modelData)
                                    onToggledTo: on => Focus.setAlarmSender(ident.modelData.account, ident.modelData.person, ident.modelData.name, on)
                                }
                            }
                        }
                    }
                    SwitchRow {
                        Layout.fillWidth: true
                        enabled: root.current !== null && root.current.saved
                        label: App.tr("contacts-alarm-contact", App.revision)
                        hint: root.current && root.current.saved
                            ? App.tr("contacts-alarm-contact-hint", App.revision)
                            : App.tr("contacts-alarm-keep", App.revision)
                        value: root.current !== null && root.alarm.contacts.indexOf(root.current.id) >= 0
                        onToggledTo: on => Focus.setAlarmContact(root.current.id, on)
                    }
                    Flow {
                        Layout.fillWidth: true
                        spacing: Theme.s2
                        AppButton {
                            kind: "primary"
                            text: App.tr("contacts-merge", App.revision)
                            onClicked: root.picking = true
                        }
                        AppButton {
                            visible: root.current !== null && !root.current.saved
                            text: App.tr("contacts-keep", App.revision)
                            onClicked: Contacts.keep(root.current.id)
                        }
                        AppButton {
                            visible: root.current !== null && root.current.saved
                            text: App.tr("contacts-split-all", App.revision)
                            onClicked: Contacts.splitAll(root.current.id)
                        }
                    }
                }
            }
        }
    }

    // ---- the suggestions ----
    ColumnLayout {
        visible: root.tab === "suggestions"
        spacing: Theme.s2
        Layout.fillWidth: true
        Txt {
            text: App.tr("contacts-suggestions-intro", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Txt {
            visible: root.suggestions.length === 0
            text: App.tr("contacts-suggestions-empty", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        ListView {
            id: suggestionView
            visible: root.suggestions.length > 0
            Layout.fillWidth: true
            Layout.preferredHeight: Theme.px(360)
            clip: true
            spacing: Theme.s2
            model: root.suggestions
            boundsBehavior: Flickable.StopAtBounds
            ScrollBar.vertical: AppScrollBar {}
            delegate: Rectangle {
                id: card
                required property var modelData
                readonly property var a: root.entryById(modelData.a)
                readonly property var b: root.entryById(modelData.b)
                width: ListView.view.width
                height: cardCol.implicitHeight + 2 * Theme.s3
                radius: Theme.radiusM
                color: Theme.card
                border.color: Theme.line
                ColumnLayout {
                    id: cardCol
                    anchors.fill: parent
                    anchors.margins: Theme.s3
                    spacing: Theme.s2
                    Txt {
                        text: card.a && card.b
                            ? App.trArgs("contacts-suggestion", JSON.stringify({ a: card.a.name, aAccounts: root.accountsOf(card.a), b: card.b.name, bAccounts: root.accountsOf(card.b) }), App.revision)
                            : ""
                        font.bold: true
                        Layout.fillWidth: true
                    }
                    Txt {
                        text: root.whyText(card.modelData.why)
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                    Flow {
                        spacing: Theme.s2
                        Layout.fillWidth: true
                        AppButton {
                            kind: "primary"
                            text: App.tr("contacts-suggestion-merge", App.revision)
                            onClicked: Contacts.merge(card.modelData.a, card.modelData.b)
                        }
                        AppButton {
                            text: App.tr("contacts-suggestion-not", App.revision)
                            onClicked: Contacts.dismiss(card.modelData.a, card.modelData.b)
                        }
                    }
                }
            }
        }
        AppButton {
            visible: root.data.dismissed > 0
            text: App.trArgs("contacts-dismissed-clear", JSON.stringify({ n: root.data.dismissed }), App.revision)
            onClicked: Contacts.clearDismissed()
        }
    }
}
