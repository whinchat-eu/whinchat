import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "DateGrid.js" as G

// A date range for the search filters (sidebar colours): two fields for typing (2026-01-31) and a
// month grid for picking. The first pick sets a single day, the second makes it a range (the two
// days are put in order). Keys on the grid: arrows move a day or a week, Page up/down a month
// (with Shift a year), Home/End the start and end of the week, Enter or Space picks. A range
// whose texts are not dates, or whose start is after its end, does not apply: `error` says why
// and `fromMs` / `toMs` stay as they were.
ColumnLayout {
    id: root
    // The range as the search takes it: the start of the first day and the last millisecond of
    // the last day, local time; 0 for no limit on that side.
    property real fromMs: 0
    property real toMs: 0
    readonly property alias fromField: fromInput
    readonly property alias toField: toInput
    readonly property alias grid: gridScope
    // "", "invalid" (a text is no date) or "reversed" (the start is after the end).
    readonly property string error: parsed.error
    readonly property var parsed: G.readRange(fromInput.text, toInput.text)
    // The day the keys are on, and the first day of a range that is being picked.
    property var cursor: G.ofMs(Date.now())
    property var anchor: null
    readonly property int firstDay: (Qt.locale(Util.language || "en").firstDayOfWeek + 6) % 7
    readonly property var cells: G.monthCells(cursor.y, cursor.m, firstDay)
    signal applied()

    function longDate(day) {
        return new Date(day.y, day.m - 1, day.d).toLocaleDateString(Qt.locale(Util.language || "en"), Locale.LongFormat)
    }
    function monthTitle() {
        return new Date(cursor.y, cursor.m - 1, 1).toLocaleDateString(Qt.locale(Util.language || "en"), "MMMM yyyy")
    }
    function inRange(day) {
        const r = parsed
        if (r.error !== "" || (!r.from && !r.to))
            return false
        if (r.from && G.compare(day, r.from) < 0)
            return false
        if (r.to && G.compare(day, r.to) > 0)
            return false
        return true
    }
    function isEdge(day) {
        const r = parsed
        return r.error === "" && ((r.from && G.compare(day, r.from) === 0) || (r.to && G.compare(day, r.to) === 0))
    }
    // Takes the typed texts when they are a valid range.
    function commit() {
        const r = parsed
        if (r.error !== "")
            return
        const from = r.from ? G.startMs(r.from) : 0
        const to = r.to ? G.endMs(r.to) : 0
        if (from !== fromMs || to !== toMs) {
            fromMs = from
            toMs = to
            applied()
        }
    }
    function pick(day) {
        cursor = day
        if (anchor === null) {
            anchor = day
            fromInput.text = G.toIso(day)
            toInput.text = G.toIso(day)
        } else {
            const both = G.ordered(anchor, day)
            fromInput.text = G.toIso(both[0])
            toInput.text = G.toIso(both[1])
            anchor = null
        }
        commit()
    }
    function clear() {
        anchor = null
        fromInput.text = ""
        toInput.text = ""
        commit()
    }
    function moveTo(day) {
        cursor = day
    }

    spacing: Theme.s2

    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.s2
        InputField {
            id: fromInput
            night: true
            invalid: root.error !== ""
            placeholderText: App.tr("search-date-from", App.revision)
            Accessible.name: App.tr("search-date-from", App.revision)
            Accessible.description: App.tr("search-date-format", App.revision)
            inputMethodHints: Qt.ImhDate | Qt.ImhNoPredictiveText
            Layout.fillWidth: true
            Layout.preferredWidth: 1
            onTextEdited: { root.anchor = null; root.commit() }
        }
        InputField {
            id: toInput
            night: true
            invalid: root.error !== ""
            placeholderText: App.tr("search-date-to", App.revision)
            Accessible.name: App.tr("search-date-to", App.revision)
            Accessible.description: App.tr("search-date-format", App.revision)
            inputMethodHints: Qt.ImhDate | Qt.ImhNoPredictiveText
            Layout.fillWidth: true
            Layout.preferredWidth: 1
            onTextEdited: { root.anchor = null; root.commit() }
        }
    }
    Txt {
        visible: root.error !== ""
        text: App.tr("search-date-error-" + root.error, App.revision)
        color: Theme.sidebarText
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
    }
    Txt {
        visible: root.error === "" && root.anchor !== null
        text: App.tr("search-date-pick-end", App.revision)
        color: Theme.sidebarMuted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }

    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.s1
        IconButton {
            objectName: "prevMonth"
            glyph: "caret-left"
            night: true
            tip: App.tr("search-date-prev-month", App.revision)
            onClicked: root.moveTo(G.addMonths(root.cursor, -1))
        }
        Txt {
            objectName: "monthTitle"
            text: root.monthTitle()
            color: Theme.sidebarText
            horizontalAlignment: Text.AlignHCenter
            Layout.fillWidth: true
            Accessible.role: Accessible.Heading
            Accessible.name: text
        }
        IconButton {
            objectName: "nextMonth"
            glyph: "caret-right"
            night: true
            tip: App.tr("search-date-next-month", App.revision)
            onClicked: root.moveTo(G.addMonths(root.cursor, 1))
        }
        AppButton {
            objectName: "clearDates"
            visible: fromInput.text !== "" || toInput.text !== ""
            night: true
            kind: "ghost"
            text: App.tr("search-date-clear", App.revision)
            onClicked: root.clear()
        }
    }

    FocusScope {
        id: gridScope
        activeFocusOnTab: true
        Layout.fillWidth: true
        implicitHeight: weekdays.height + days.height + Theme.s1
        Accessible.role: Accessible.Table
        Accessible.name: App.tr("search-date-grid", App.revision)
        Accessible.description: App.tr("search-date-grid-help", App.revision)

        readonly property real cellWidth: Math.floor(width / 7)

        function step(day) { root.moveTo(day) }
        // Page Up and Page Down belong to the grid, also with Shift (a year): the window's
        // Shift+Page Up (to the first unread message) must not take them.
        Keys.onShortcutOverride: event => event.accepted = (event.key === Qt.Key_PageUp || event.key === Qt.Key_PageDown)
        Keys.onPressed: event => {
            const c = root.cursor
            const big = (event.modifiers & Qt.ShiftModifier) !== 0
            let next = null
            switch (event.key) {
            case Qt.Key_Left: next = G.addDays(c, -1); break
            case Qt.Key_Right: next = G.addDays(c, 1); break
            case Qt.Key_Up: next = G.addDays(c, -7); break
            case Qt.Key_Down: next = G.addDays(c, 7); break
            case Qt.Key_PageUp: next = G.addMonths(c, big ? -12 : -1); break
            case Qt.Key_PageDown: next = G.addMonths(c, big ? 12 : 1); break
            case Qt.Key_Home: next = G.weekStart(c, root.firstDay); break
            case Qt.Key_End: next = G.weekEnd(c, root.firstDay); break
            case Qt.Key_Return:
            case Qt.Key_Enter:
            case Qt.Key_Space:
                root.pick(c)
                event.accepted = true
                return
            default:
                return
            }
            root.moveTo(next)
            event.accepted = true
        }

        Row {
            id: weekdays
            Repeater {
                model: 7
                delegate: Txt {
                    required property int index
                    width: gridScope.cellWidth
                    height: Theme.control * 0.7
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                    color: Theme.sidebarMuted
                    font.pixelSize: Theme.fontSmall
                    text: Qt.locale(Util.language || "en").dayName((root.firstDay + index + 1) % 7, Locale.NarrowFormat)
                    Accessible.ignored: true
                }
            }
        }
        Grid {
            id: days
            y: weekdays.height + Theme.s1
            columns: 7
            Repeater {
                model: root.cells
                delegate: Rectangle {
                    id: cell
                    required property var modelData
                    readonly property bool onCursor: G.compare(modelData, root.cursor) === 0
                    readonly property bool inside: root.inRange(modelData)
                    readonly property bool edge: root.isEdge(modelData)
                    width: gridScope.cellWidth
                    height: Theme.control
                    radius: Theme.radiusM
                    color: edge ? Theme.sidebarText : inside ? Theme.sidebarSelected : "transparent"
                    border.width: onCursor && gridScope.activeFocus ? 3 : onCursor ? 1 : 0
                    border.color: gridScope.activeFocus ? Theme.sidebarFocus : Theme.sidebarOutline
                    objectName: "day-" + G.toIso(modelData)
                    Accessible.role: Accessible.Button
                    Accessible.name: root.longDate(modelData)
                    Accessible.description: edge ? App.tr("search-date-selected", App.revision)
                        : inside ? App.tr("search-date-in-range", App.revision) : ""
                    Accessible.onPressAction: root.pick(modelData)
                    Txt {
                        anchors.centerIn: parent
                        text: cell.modelData.d
                        wrapMode: Text.NoWrap
                        font.pixelSize: Theme.fontSmall
                        font.bold: cell.edge
                        color: cell.edge ? Theme.sidebar : cell.modelData.inMonth ? Theme.sidebarText : Theme.sidebarMuted
                    }
                    MouseArea {
                        anchors.fill: parent
                        onClicked: {
                            gridScope.forceActiveFocus()
                            root.pick(cell.modelData)
                        }
                    }
                }
            }
        }
    }
}
