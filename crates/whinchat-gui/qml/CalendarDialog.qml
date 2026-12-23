import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "CalendarGrid.js" as G
import "CalendarEdit.js" as E

// The calendar of all accounts that offer one: a week as a time grid or an agenda. Accounts
// keep the colour and abbreviation of the account list; appointments of different accounts that
// overlap are marked in the grid and in the list. Keys (the grid or the list has the focus):
// Left and Right change the period, Up and Down move through the appointments, T is today, W
// and A switch the view, F5 refreshes (docs/calendar.md). Where the person allowed editing an
// account (privacy settings of the account, off by default), N makes a new appointment, Enter
// changes the selected one and Delete deletes it; every such action shows a question that names
// the account, the title and the time, and nothing is written before it is confirmed.
AppDialog {
    id: root
    title: App.tr("calendar-title", App.revision)
    preferredWidth: Theme.px(880)

    // "week" or "agenda"
    property string mode: "week"
    // Local midnight of the first shown day.
    property double anchor: 0
    readonly property int spanDays: mode === "week" ? 7 : 30
    readonly property double periodEnd: addDays(anchor, spanDays)
    readonly property var data: parse(Calendar.agendaJson)
    readonly property var accounts: data.accounts
    // The local midnights of the shown week, and its appointments with their texts.
    readonly property var weekDays: G.dayList(anchor, 7)
    property var weekEvents: []
    property string shownSignature: ""
    readonly property int overlapCount: data.conflicts.length
    // The list of appointments (the tests drive it with the keys).
    readonly property alias list: view
    // The state of editing: { accounts: { key: { allowed, canWrite, scope, editable } }, pending, result }.
    readonly property var edit: parseEdit(Calendar.editJson)
    // The accounts that can be edited, as the form takes them.
    readonly property var editAccounts: accounts.filter(a => (edit.accounts[a.key] || {}).editable === true)
    readonly property alias editor: eventDialog
    readonly property alias confirmDialog: confirmDialog
    // The week grid (the tests drive it with the keys).
    readonly property alias grid: weekGrid

    function parse(json) {
        try {
            const v = JSON.parse(json)
            if (v && v.events && v.accounts && v.conflicts)
                return v
        } catch (e) {
        }
        return { accounts: [], events: [], conflicts: [], loading: false }
    }
    function parseEdit(json) {
        try {
            const v = JSON.parse(json)
            if (v && v.accounts)
                return v
        } catch (e) {
        }
        return { accounts: {}, pending: null, result: null }
    }
    // The appointment of the agenda JSON with this id.
    function eventById(id) {
        return data.events.find(e => e.id === id) || null
    }
    // The appointment that is selected in the grid or the list.
    function currentEvent() {
        if (mode === "week")
            return weekGrid.current
        return view.currentIndex >= 0 && view.currentIndex < rows.count ? eventById(rows.get(view.currentIndex).eventId) : null
    }
    function newAppointment(ms) {
        if (editAccounts.length === 0)
            return
        const day = ms !== undefined ? ms : (anchor <= Date.now() && Date.now() < periodEnd ? Date.now() : anchor)
        eventDialog.startNew(editAccounts[0].key, day)
    }
    function changeAppointment(e) {
        if (e && E.canEditEvent(e, edit.accounts))
            eventDialog.startChange(e)
    }
    function deleteAppointment(e) {
        if (e && E.canEditEvent(e, edit.accounts))
            Calendar.proposeEdit("delete", e.account, e.id, "{}")
    }
    function startOfDay(ms) {
        const d = new Date(ms)
        d.setHours(0, 0, 0, 0)
        return d.getTime()
    }
    function addDays(ms, n) {
        const d = new Date(ms)
        d.setDate(d.getDate() + n)
        return d.getTime()
    }
    function weekStart(ms) {
        const d = new Date(startOfDay(ms))
        const first = Qt.locale(Util.language || "en").firstDayOfWeek % 7
        d.setDate(d.getDate() - (d.getDay() - first + 7) % 7)
        return d.getTime()
    }
    function goToday() {
        anchor = mode === "week" ? weekStart(Date.now()) : startOfDay(Date.now())
    }
    function step(delta) {
        anchor = addDays(anchor, delta * spanDays)
    }
    function setMode(m) {
        if (m === mode)
            return
        mode = m
        goToday()
    }
    function refresh() {
        Calendar.refresh(true)
    }
    function dayLabel(ms) {
        return new Date(ms).toLocaleDateString(Qt.locale(Util.language || "en"), "dddd, d. MMMM")
    }
    function periodText() {
        const loc = Qt.locale(Util.language || "en")
        const last = addDays(anchor, spanDays - 1)
        return App.trArgs("calendar-period", JSON.stringify({
            from: new Date(anchor).toLocaleDateString(loc, Locale.ShortFormat),
            to: new Date(last).toLocaleDateString(loc, Locale.ShortFormat) }), App.revision)
    }
    function timeText(e) {
        if (e.allDay)
            return App.tr("calendar-all-day", App.revision)
        return Util.clockTime(e.startMs) + " – " + Util.clockTime(e.endMs)
    }
    // The text for the result of a write; the refusals and errors have texts of their own.
    function resultText(r) {
        const args = JSON.stringify({ account: r.accountLabel, title: r.title, scope: r.scope })
        if (r.state === "done")
            return App.trArgs("calendar-result-" + r.op, args, App.revision)
        if (r.state === "conflict")
            return App.trArgs("calendar-result-conflict", args, App.revision)
        if (r.state === "denied")
            return App.trArgs("calendar-result-denied", args, App.revision)
        if (r.state === "refused")
            return App.tr("calendar-refused-" + r.reason, App.revision)
        return App.trArgs("calendar-error-" + (r.reason === "" ? "service" : r.reason), args, App.revision)
    }
    function titleText(e) {
        return e.mirrored ? App.tr("calendar-mirrored", App.revision)
             : e.title === "" ? App.tr("calendar-hidden-title", App.revision) : e.title
    }
    function statusText(e) {
        return ["tentative", "free", "oof", "elsewhere"].indexOf(e.status) >= 0 ? App.tr("calendar-" + e.status, App.revision) : ""
    }
    function overlapText(e) {
        return e.conflict < 0 ? "" : App.trArgs("calendar-conflict", JSON.stringify({ accounts: e.conflictWith.join(", ") }), App.revision)
    }

    // The appointment with the texts the grid shows.
    function decorate(e) {
        return Object.assign({}, e, { titleText: titleText(e), timeText: timeText(e), statusText: statusText(e),
                                      overlapText: overlapText(e) })
    }
    // Rebuilds the grid or the list from the data and the period; what is shown stays as it is
    // (scroll position, focus) when nothing changed.
    function rebuild() {
        if (mode === "week") {
            const week = data.events.map(decorate)
            const sig = JSON.stringify(week)
            if (sig !== shownSignature) {
                shownSignature = sig
                weekEvents = week
            }
            return
        }
        const list = []
        for (let n = 0; n < spanDays; ++n) {
            const d0 = addDays(anchor, n)
            const d1 = addDays(anchor, n + 1)
            for (const e of data.events) {
                const b = G.dayBounds(e)
                if (!(b[0] < d1 && b[1] > d0))
                    continue
                list.push({ dayMs: d0, dayText: dayLabel(d0), abbr: e.abbr, swatch: e.color, account: e.account,
                            eventId: e.id, title: titleText(e), time: timeText(e), status: statusText(e), location: e.location,
                            overlap: overlapText(e), hasOverlap: e.conflict >= 0, allDay: e.allDay })
            }
        }
        const signature = JSON.stringify(list)
        if (signature === shownSignature)
            return
        shownSignature = signature
        const keep = view.currentIndex
        rows.clear()
        for (const r of list)
            rows.append(r)
        view.currentIndex = Math.max(0, Math.min(keep, rows.count - 1))
    }
    // The keys of both views; true when the key was used.
    function handleKey(event) {
        const k = event.key
        if (event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier))
            return false
        if (k === Qt.Key_Left)
            step(-1)
        else if (k === Qt.Key_Right)
            step(1)
        else if (k === Qt.Key_T)
            goToday()
        else if (k === Qt.Key_W)
            setMode("week")
        else if (k === Qt.Key_A)
            setMode("agenda")
        else if (k === Qt.Key_F5)
            refresh()
        else if (k === Qt.Key_N && editAccounts.length > 0)
            newAppointment(currentEvent() ? currentEvent().startMs : undefined)
        else if ((k === Qt.Key_Return || k === Qt.Key_Enter) && currentEvent() && editAccounts.length > 0)
            changeAppointment(currentEvent())
        else if (k === Qt.Key_Delete && currentEvent() && editAccounts.length > 0)
            deleteAppointment(currentEvent())
        else
            return false
        return true
    }
    function request() {
        // Not `periodEnd`: when a change of the anchor or the mode calls this, that binding may not have been updated yet.
        Calendar.setRange(anchor, addDays(anchor, mode === "week" ? 7 : 30))
        rebuild()
    }
    onAnchorChanged: if (visible) request()
    function focusView() {
        (mode === "week" ? weekGrid : view).forceActiveFocus()
    }
    onModeChanged: {
        shownSignature = ""
        if (visible) {
            request()
            Qt.callLater(focusView)
        }
    }
    onDataChanged: rebuild()
    onAboutToShow: {
        goToday()
        request()
    }
    onOpened: focusView()
    Connections {
        target: App
        function onRevisionChanged() { root.rebuild() }
    }

    ListModel { id: rows }

    // --- toolbar; in a narrow dialog three rows (the steps, the period, the views), so that nothing
    // runs past the edge
    GridLayout {
        readonly property bool narrow: root.availableWidth < Theme.px(560)
        Layout.fillWidth: true
        columns: narrow ? 3 : 7
        columnSpacing: Theme.s2
        rowSpacing: Theme.s1
        IconButton {
            glyph: "caret-left"
            tip: App.tr("calendar-prev", App.revision)
            onClicked: root.step(-1)
        }
        AppButton {
            text: App.tr("calendar-today", App.revision)
            onClicked: root.goToday()
        }
        IconButton {
            glyph: "caret-right"
            tip: App.tr("calendar-next", App.revision)
            onClicked: root.step(1)
        }
        Txt {
            text: root.periodText()
            font.bold: true
            Layout.fillWidth: true
            Layout.columnSpan: parent.narrow ? 3 : 1
            Layout.leftMargin: parent.narrow ? 0 : Theme.s2
            Accessible.role: Accessible.Heading
        }
        ChoiceButton {
            label: App.tr("calendar-view-week", App.revision)
            on: root.mode === "week"
            onClicked: root.setMode("week")
        }
        ChoiceButton {
            label: App.tr("calendar-view-agenda", App.revision)
            on: root.mode === "agenda"
            onClicked: root.setMode("agenda")
        }
        IconButton {
            glyph: "arrow-clockwise"
            tip: App.tr("calendar-refresh", App.revision)
            onClicked: root.refresh()
        }
    }
    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.s2
        Txt {
            text: App.tr(root.editAccounts.length > 0 ? "calendar-editable-note" : "calendar-readonly", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        AppButton {
            visible: root.editAccounts.length > 0
            glyph: "plus"
            text: App.tr("calendar-new", App.revision)
            onClicked: root.newAppointment()
        }
    }
    // What happened to the last write.
    Rectangle {
        id: resultBox
        readonly property var r: root.edit.result
        visible: r !== null && r !== undefined
        Layout.fillWidth: true
        implicitHeight: resultRow.implicitHeight + 2 * Theme.s2
        radius: Theme.radiusM
        color: r && r.state === "done" ? Theme.card : Theme.warnBg
        border.width: 1
        border.color: r && r.state === "done" ? Theme.success : Theme.warn
        Accessible.role: Accessible.AlertMessage
        Accessible.name: resultText.text
        RowLayout {
            id: resultRow
            anchors.fill: parent
            anchors.margins: Theme.s2
            spacing: Theme.s2
            Txt {
                id: resultText
                Layout.fillWidth: true
                text: resultBox.r ? root.resultText(resultBox.r) : ""
                Accessible.ignored: true
            }
            AppButton {
                text: App.tr("calendar-result-dismiss", App.revision)
                onClicked: Calendar.dismissEditResult()
            }
        }
    }

    // --- the accounts, each with its colour and what it shows
    Txt {
        visible: root.accounts.length === 0
        text: App.tr("calendar-no-accounts", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Flow {
        visible: root.accounts.length > 0
        spacing: Theme.s2
        Layout.fillWidth: true
        Accessible.role: Accessible.Grouping
        Accessible.name: App.tr("calendar-accounts", App.revision)
        Repeater {
            model: root.accounts
            delegate: Rectangle {
                id: chipRoot
                required property var modelData
                readonly property string stateText: App.tr("calendar-status-" + modelData.status, App.revision)
                width: chip.implicitWidth + 2 * Theme.s3
                height: Theme.px(28)
                radius: height / 2
                color: Theme.card
                border.width: 1
                border.color: modelData.status === "ok" ? Theme.outline : Theme.warn
                Accessible.role: Accessible.StaticText
                Accessible.name: modelData.label + ": " + stateText
                Row {
                    id: chip
                    anchors.centerIn: parent
                    spacing: Theme.s2
                    Rectangle {
                        width: Theme.px(12)
                        height: width
                        radius: width / 2
                        color: modelData.color
                        anchors.verticalCenter: parent.verticalCenter
                    }
                    Txt {
                        text: modelData.abbr + "  " + modelData.label
                            + (modelData.status === "ok" ? "" : " – " + chipRoot.stateText)
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                        anchors.verticalCenter: parent.verticalCenter
                        Accessible.ignored: true
                    }
                }
            }
        }
    }
    // Why an account has nothing to show: the permission that is missing, the error, the switch.
    Repeater {
        model: root.accounts.filter(a => a.status !== "ok" && a.status !== "loading")
        delegate: Txt {
            required property var modelData
            Layout.fillWidth: true
            color: Theme.warn
            font.pixelSize: Theme.fontSmall
            text: modelData.status === "denied"
                    ? (modelData.scope !== ""
                       ? App.trArgs("calendar-denied", JSON.stringify({ account: modelData.label, scope: modelData.scope }), App.revision)
                       : App.trArgs("calendar-denied-generic", JSON.stringify({ account: modelData.label }), App.revision))
                : modelData.status === "off" ? App.trArgs("calendar-off-text", JSON.stringify({ account: modelData.label }), App.revision)
                : modelData.status === "blocked" ? App.trArgs("calendar-blocked-text", JSON.stringify({ account: modelData.label }), App.revision)
                : App.trArgs("calendar-error-" + modelData.error, JSON.stringify({ account: modelData.label }), App.revision)
            Accessible.role: Accessible.StaticText
            Accessible.name: text
        }
    }

    // --- the week
    CalendarWeekGrid {
        id: weekGrid
        visible: root.mode === "week" && root.accounts.length > 0
        Layout.fillWidth: true
        Layout.preferredHeight: visible ? Theme.px(440) : 0
        days: root.weekDays
        events: root.weekEvents
        onUnhandledKey: event => event.accepted = root.handleKey(event)
        onActivated: event => root.changeAppointment(event)
        onCreateRequested: ms => root.newAppointment(ms)
    }
    Txt {
        visible: root.mode === "week" && root.accounts.length > 0 && weekGrid.shown.length === 0
        text: Calendar.loading ? App.tr("calendar-loading", App.revision) : App.tr("calendar-none", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
        Accessible.role: Accessible.StaticText
    }
    Txt {
        visible: root.overlapCount > 0
        text: App.trArgs("calendar-conflicts-count", JSON.stringify({ n: root.overlapCount }), App.revision)
        color: Theme.warn
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.StaticText
    }

    // --- the appointments
    Txt {
        visible: root.mode === "agenda" && root.accounts.length > 0 && view.count === 0
        text: Calendar.loading ? App.tr("calendar-loading", App.revision) : App.tr("calendar-none", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
        Accessible.role: Accessible.StaticText
    }
    ListView {
        id: view
        visible: root.mode === "agenda" && count > 0
        Layout.fillWidth: true
        Layout.preferredHeight: Theme.px(340)
        clip: true
        model: rows
        spacing: 2
        keyNavigationEnabled: true
        activeFocusOnTab: true
        boundsBehavior: Flickable.StopAtBounds
        Accessible.role: Accessible.List
        Accessible.name: App.tr("calendar-list-name", App.revision)
        Accessible.description: App.tr("calendar-keys-hint", App.revision)
        ScrollBar.vertical: AppScrollBar {}
        section.property: "dayText"
        section.criteria: ViewSection.FullString
        section.delegate: Txt {
            required property string section
            width: view.width
            height: Theme.px(32)
            verticalAlignment: Text.AlignVCenter
            text: section
            font.bold: true
            Accessible.role: Accessible.Heading
        }
        Keys.onPressed: event => event.accepted = root.handleKey(event)
        delegate: Rectangle {
            id: card
            required property int index
            required property string abbr
            required property string swatch
            required property string title
            required property string time
            required property string status
            required property string location
            required property string overlap
            required property bool hasOverlap
            readonly property bool current: ListView.isCurrentItem && view.activeFocus
            width: view.width - Theme.s3
            height: body.implicitHeight + 2 * Theme.s2
            radius: Theme.radiusM
            color: card.current ? Theme.hover : Theme.card
            border.width: card.current ? 3 : 1
            border.color: card.current ? Theme.focus : card.hasOverlap ? Theme.warn : Theme.line
            Accessible.role: Accessible.ListItem
            Accessible.name: App.trArgs("calendar-event-name", JSON.stringify({ account: card.abbr, title: card.title, when: card.time }), App.revision)
                + (card.hasOverlap ? ", " + card.overlap : "")
            Accessible.description: [card.status, card.location].filter(s => s !== "").join(", ")
            Accessible.selectable: true
            Accessible.selected: ListView.isCurrentItem
            Rectangle {
                x: 0
                width: Theme.px(6)
                height: parent.height
                radius: Theme.radiusM
                color: card.swatch
            }
            RowLayout {
                id: body
                x: Theme.px(6) + Theme.s3
                y: Theme.s2
                width: parent.width - x - Theme.s3
                spacing: Theme.s3
                Txt {
                    text: card.time
                    font.bold: true
                    wrapMode: Text.NoWrap
                    Layout.preferredWidth: Theme.px(170)
                    Accessible.ignored: true
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 2
                    Txt {
                        text: card.title
                        Layout.fillWidth: true
                        Accessible.ignored: true
                    }
                    Txt {
                        visible: text !== ""
                        text: [card.status, card.location].filter(s => s !== "").join(" · ")
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                        Accessible.ignored: true
                    }
                    RowLayout {
                        visible: card.hasOverlap
                        spacing: Theme.s2
                        Icon {
                            name: "warning-circle"
                            color: Theme.warn
                            size: Theme.px(16)
                        }
                        Txt {
                            text: App.tr("calendar-conflict-badge", App.revision) + ": " + card.overlap
                            color: Theme.warn
                            font.pixelSize: Theme.fontSmall
                            Layout.fillWidth: true
                            Accessible.ignored: true
                        }
                    }
                }
                Txt {
                    text: card.abbr
                    font.bold: true
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.NoWrap
                    Accessible.ignored: true
                }
            }
        }
    }
    Txt {
        text: App.tr("calendar-keys-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        visible: root.editAccounts.length > 0
        text: App.tr("calendar-edit-keys-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }

    CalendarEventDialog {
        id: eventDialog
        accounts: root.editAccounts
        onDeleteAsked: (account, id) => root.deleteAppointment(root.eventById(id))
    }
    CalendarConfirmDialog {
        id: confirmDialog
        pending: root.edit.pending
    }
}
