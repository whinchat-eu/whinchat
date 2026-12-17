import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The calendar of all accounts that offer one: a week or an agenda, read only. Accounts keep
// the colour and abbreviation of the account list; appointments of different accounts that
// overlap are marked in the list and in the day strip. Keys (the list has the focus): Left and
// Right change the period, Up and Down move through the appointments, T is today, W and A
// switch the view, F5 refreshes. Nothing here changes an appointment (docs/calendar.md).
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
    // [{ ms, count, conflict, colors }] for the day strip of the week view
    property var days: []
    property string shownSignature: ""
    readonly property int overlapCount: data.conflicts.length
    // The list of appointments (the tests drive it with the keys).
    readonly property alias list: view

    function parse(json) {
        try {
            const v = JSON.parse(json)
            if (v && v.events && v.accounts && v.conflicts)
                return v
        } catch (e) {
        }
        return { accounts: [], events: [], conflicts: [], loading: false }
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
    // The days an event covers, as local midnights [first, end). All-day events are dates, not
    // moments: their day is the one of their UTC date, whatever the time zone.
    function dayBounds(e) {
        if (e.allDay) {
            const s = new Date(e.startMs)
            const t = new Date(Math.max(e.endMs, e.startMs + 86400000))
            return [new Date(s.getUTCFullYear(), s.getUTCMonth(), s.getUTCDate()).getTime(),
                    new Date(t.getUTCFullYear(), t.getUTCMonth(), t.getUTCDate()).getTime()]
        }
        return [e.startMs, Math.max(e.endMs, e.startMs + 1)]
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

    // Rebuilds the list and the day strip from the data and the period; what is shown stays as it
    // is (scroll position, focus) when nothing changed.
    function rebuild() {
        const list = []
        const strip = []
        for (let n = 0; n < spanDays; ++n) {
            const d0 = addDays(anchor, n)
            const d1 = addDays(anchor, n + 1)
            let count = 0
            let conflict = false
            const colors = []
            for (const e of data.events) {
                const b = dayBounds(e)
                if (!(b[0] < d1 && b[1] > d0))
                    continue
                count += 1
                conflict = conflict || e.conflict >= 0
                if (colors.indexOf(e.color) < 0)
                    colors.push(e.color)
                list.push({ dayMs: d0, dayText: dayLabel(d0), abbr: e.abbr, swatch: e.color, account: e.account,
                            title: titleText(e), time: timeText(e), status: statusText(e), location: e.location,
                            overlap: overlapText(e), hasOverlap: e.conflict >= 0, allDay: e.allDay })
            }
            strip.push({ ms: d0, count: count, conflict: conflict, colors: colors })
        }
        const signature = JSON.stringify([list, strip])
        if (signature === shownSignature)
            return
        shownSignature = signature
        const keep = view.currentIndex
        rows.clear()
        for (const r of list)
            rows.append(r)
        days = strip
        view.currentIndex = Math.max(0, Math.min(keep, rows.count - 1))
    }
    function request() {
        Calendar.setRange(anchor, periodEnd)
        rebuild()
    }
    // Scrolls the list to the first appointment of a day.
    function showDay(ms) {
        for (let i = 0; i < rows.count; ++i) {
            if (rows.get(i).dayMs === ms) {
                view.currentIndex = i
                view.forceActiveFocus()
                return
            }
        }
    }

    onAnchorChanged: if (visible) request()
    onModeChanged: if (visible) request()
    onDataChanged: rebuild()
    onAboutToShow: {
        goToday()
        request()
    }
    onOpened: view.forceActiveFocus()
    Connections {
        target: App
        function onRevisionChanged() { root.rebuild() }
    }

    ListModel { id: rows }

    // --- toolbar
    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.s2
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
            Layout.leftMargin: Theme.s2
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
    Txt {
        text: App.tr("calendar-readonly", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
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

    // --- the day strip (week)
    RowLayout {
        visible: root.mode === "week" && root.accounts.length > 0
        spacing: Theme.s1
        Layout.fillWidth: true
        Repeater {
            model: root.days
            delegate: Button {
                id: tile
                required property var modelData
                readonly property bool today: Util.sameDay(modelData.ms, Date.now())
                Layout.fillWidth: true
                Layout.preferredWidth: 1
                implicitHeight: Theme.px(64)
                hoverEnabled: true
                focusPolicy: Qt.StrongFocus
                Keys.onReturnPressed: clicked()
                Keys.onEnterPressed: clicked()
                Accessible.role: Accessible.Button
                Accessible.name: App.trArgs("calendar-day-count", JSON.stringify({ day: root.dayLabel(modelData.ms), n: modelData.count }), App.revision)
                    + (modelData.conflict ? ", " + App.tr("calendar-day-overlap", App.revision) : "")
                onClicked: root.showDay(modelData.ms)
                background: Rectangle {
                    radius: Theme.radiusM
                    color: tile.hovered ? Theme.hover : Theme.card
                    border.width: tile.visualFocus ? 3 : tile.today ? 2 : 1
                    border.color: tile.visualFocus ? Theme.focus : tile.today ? Theme.accent : Theme.outline
                }
                contentItem: Column {
                    spacing: 2
                    Txt {
                        width: parent.width
                        horizontalAlignment: Text.AlignHCenter
                        text: new Date(tile.modelData.ms).toLocaleDateString(Qt.locale(Util.language || "en"), "ddd d")
                        font.bold: tile.today
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                        elide: Text.ElideRight
                        Accessible.ignored: true
                    }
                    Row {
                        anchors.horizontalCenter: parent.horizontalCenter
                        spacing: 3
                        Repeater {
                            model: tile.modelData.colors
                            delegate: Rectangle {
                                required property string modelData
                                width: Theme.px(10)
                                height: width
                                radius: width / 2
                                color: modelData
                            }
                        }
                    }
                    Txt {
                        width: parent.width
                        horizontalAlignment: Text.AlignHCenter
                        text: tile.modelData.count + (tile.modelData.conflict ? " !" : "")
                        color: tile.modelData.conflict ? Theme.warn : Theme.muted
                        font.pixelSize: Theme.fontSmall
                        font.bold: tile.modelData.conflict
                        wrapMode: Text.NoWrap
                        Accessible.ignored: true
                    }
                }
            }
        }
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
        visible: root.accounts.length > 0 && view.count === 0
        text: Calendar.loading ? App.tr("calendar-loading", App.revision) : App.tr("calendar-none", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
        Accessible.role: Accessible.StaticText
    }
    ListView {
        id: view
        visible: count > 0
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
        Keys.onPressed: event => {
            const k = event.key
            if (event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier))
                return
            event.accepted = true
            if (k === Qt.Key_Left)
                root.step(-1)
            else if (k === Qt.Key_Right)
                root.step(1)
            else if (k === Qt.Key_T)
                root.goToday()
            else if (k === Qt.Key_W)
                root.setMode("week")
            else if (k === Qt.Key_A)
                root.setMode("agenda")
            else if (k === Qt.Key_F5)
                root.refresh()
            else
                event.accepted = false
        }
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
}
