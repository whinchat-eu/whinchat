import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "CalendarGrid.js" as G

// The week as a time grid: the days as columns, the hours down the side, an all-day strip on
// top, every appointment a block placed and sized by its time, overlapping ones side by side,
// and a line at the current time. The blocks keep the colour of their account. The layout
// maths is in CalendarGrid.js.
//
// `events` are the events of the agenda JSON, each with the texts the dialog made for it:
// `titleText`, `timeText`, `statusText`, `overlapText`. Keys (the grid has the focus): Up and
// Down move through the appointments in time order, Home and End go to the first and last,
// Enter opens the appointment; other keys are passed on (`unhandledKey`).
FocusScope {
    id: root
    property var days: []
    property var events: []
    property double now: Date.now()
    property real hourHeight: Theme.px(44)
    readonly property real gutter: Theme.px(68)
    readonly property real columnWidth: days.length > 0 ? (width - gutter) / days.length : 0
    // The appointments that touch the shown days, in agenda order.
    readonly property var shown: {
        if (days.length === 0)
            return []
        const end = G.addDays(days[days.length - 1], 1)
        return events.filter(e => {
            const b = G.dayBounds(e)
            return b[0] < end && b[1] > days[0]
        })
    }
    readonly property var timed: shown.filter(e => !e.allDay)
    readonly property var allDay: G.allDayBars(shown, days)
    // [{ day, index, start, end, col, cols }]: `index` is the place in `shown`.
    readonly property var blocks: {
        const out = []
        days.forEach((d0, day) => {
            for (const b of G.layoutDay(shown, d0, G.addDays(d0, 1)))
                out.push({ day: day, index: b.index, start: b.start, end: b.end, col: b.col, cols: b.cols })
        })
        return out
    }
    readonly property var mark: G.nowMark(now, days)
    property int currentIndex: -1
    readonly property var current: currentIndex >= 0 && currentIndex < shown.length ? shown[currentIndex] : null
    readonly property alias flick: scroller
    readonly property alias blockRepeater: blockList
    readonly property alias barRepeater: barList
    readonly property alias allDayStrip: strip
    readonly property alias allDayLabel: allDayText
    signal activated(var event)
    signal createRequested(double ms)
    signal unhandledKey(var event)

    implicitHeight: Theme.px(440)
    activeFocusOnTab: true
    Accessible.role: Accessible.List
    Accessible.name: App.tr("calendar-list-name", App.revision)
    Accessible.description: App.tr("calendar-keys-hint", App.revision)

    onShownChanged: if (currentIndex >= shown.length) currentIndex = shown.length - 1
    onDaysChanged: scrollToStart()

    function scrollToStart() {
        scroller.contentY = Math.min(G.minutesToY(G.initialMinutes(shown, days, now), hourHeight),
                                     Math.max(0, scroller.contentHeight - scroller.height))
    }
    // Scrolls so that the appointment `index` of `shown` is in view.
    function reveal(index) {
        const e = shown[index]
        if (!e || e.allDay)
            return
        const b = blocks.find(x => x.index === index)
        if (!b)
            return
        const top = G.minutesToY(b.start, hourHeight)
        const bottom = G.minutesToY(b.end, hourHeight)
        if (top < scroller.contentY)
            scroller.contentY = top
        else if (bottom > scroller.contentY + scroller.height)
            scroller.contentY = Math.min(bottom - scroller.height, scroller.contentHeight - scroller.height)
    }
    function select(index) {
        currentIndex = index
        reveal(index)
        forceActiveFocus()
    }
    function dayText(ms) {
        return new Date(ms).toLocaleDateString(Qt.locale(Util.language || "en"), "ddd d")
    }
    function dayName(ms) {
        return new Date(ms).toLocaleDateString(Qt.locale(Util.language || "en"), "dddd, d. MMMM")
    }
    function blockName(e) {
        return App.trArgs("calendar-event-name", JSON.stringify({ account: e.abbr, title: e.titleText, when: e.timeText }), App.revision)
            + (e.conflict >= 0 ? ", " + e.overlapText : "")
    }
    // The block of the appointment `index` of `shown` (the first one when it spans days).
    function blockOf(index) {
        for (let i = 0; i < blockList.count; ++i) {
            const it = blockList.itemAt(i)
            if (it && it.shownIndex === index)
                return it
        }
        return null
    }

    Keys.onPressed: event => {
        const k = event.key
        if (event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier)) {
            root.unhandledKey(event)
            return
        }
        event.accepted = true
        if (k === Qt.Key_Down)
            root.select(G.stepIndex(currentIndex, 1, shown.length))
        else if (k === Qt.Key_Up)
            root.select(G.stepIndex(currentIndex < 0 ? 0 : currentIndex, -1, shown.length))
        else if (k === Qt.Key_Home)
            root.select(shown.length > 0 ? 0 : -1)
        else if (k === Qt.Key_End)
            root.select(shown.length - 1)
        else if ((k === Qt.Key_Return || k === Qt.Key_Enter) && current)
            root.activated(current)
        else {
            event.accepted = false
            root.unhandledKey(event)
        }
    }

    Timer {
        interval: 60000
        running: root.visible
        repeat: true
        onTriggered: root.now = Date.now()
    }

    // --- the days
    Row {
        id: header
        x: root.gutter
        width: parent.width - root.gutter
        height: Theme.px(34)
        Repeater {
            model: root.days
            delegate: Item {
                id: head
                required property double modelData
                readonly property bool today: Util.sameDay(modelData, root.now)
                width: root.columnWidth
                height: header.height
                Accessible.role: Accessible.Heading
                Accessible.name: root.dayName(modelData)
                Rectangle {
                    anchors.centerIn: parent
                    width: Math.min(parent.width - Theme.s1, label.implicitWidth + 2 * Theme.s2)
                    height: Theme.px(26)
                    radius: height / 2
                    color: head.today ? Theme.accent : "transparent"
                    Txt {
                        id: label
                        anchors.centerIn: parent
                        text: root.dayText(head.modelData)
                        color: head.today ? Theme.accentText : Theme.text
                        font.bold: head.today
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                        Accessible.ignored: true
                    }
                }
            }
        }
    }

    // --- the all-day strip
    Item {
        id: strip
        y: header.height
        width: parent.width
        // At least as high as the label, which may take two lines ("Toute la journée").
        height: root.allDay.lanes === 0 ? 0 : Math.max(root.allDay.lanes * Theme.px(24) + Theme.s1, allDayText.height + Theme.s1)
        visible: root.allDay.lanes > 0
        Txt {
            id: allDayText
            x: Theme.s1
            width: root.gutter - Theme.s2
            text: App.tr("calendar-all-day", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            elide: Text.ElideRight
            wrapMode: Text.Wrap
            maximumLineCount: 2
            Accessible.ignored: true
        }
        Repeater {
            id: barList
            model: root.allDay.bars
            delegate: Rectangle {
                id: bar
                required property var modelData
                readonly property var event: root.shown[modelData.index]
                readonly property bool isCurrent: modelData.index === root.currentIndex
                x: root.gutter + modelData.first * root.columnWidth + 1
                y: modelData.lane * Theme.px(24) + 2
                width: (modelData.last - modelData.first + 1) * root.columnWidth - 2
                height: Theme.px(22)
                radius: Theme.radiusS
                color: Qt.tint(Theme.card, Qt.alpha(event.color, 0.22))
                border.width: isCurrent ? 3 : 1
                border.color: isCurrent ? Theme.focus : event.conflict >= 0 ? Theme.warn : Theme.line
                Accessible.role: Accessible.ListItem
                Accessible.name: root.blockName(event)
                Accessible.selectable: true
                Accessible.selected: isCurrent
                Rectangle {
                    width: Theme.px(5)
                    height: parent.height
                    radius: Theme.radiusS
                    color: bar.event.color
                }
                Txt {
                    x: Theme.px(9)
                    width: parent.width - x - Theme.s1
                    anchors.verticalCenter: parent.verticalCenter
                    text: bar.event.abbr + "  " + bar.event.titleText
                    font.pixelSize: Theme.fontSmall
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Accessible.ignored: true
                }
                MouseArea {
                    anchors.fill: parent
                    onClicked: root.select(bar.modelData.index)
                    onDoubleClicked: root.activated(bar.event)
                }
            }
        }
    }

    // --- the hours
    Rectangle {
        anchors.fill: scroller
        color: "transparent"
        border.width: 1
        border.color: Theme.line
    }
    Flickable {
        id: scroller
        y: header.height + strip.height
        width: parent.width
        height: parent.height - y
        contentWidth: width
        contentHeight: 24 * root.hourHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        ScrollBar.vertical: AppScrollBar {}

        // hour lines and labels
        Repeater {
            model: 24
            delegate: Item {
                required property int index
                y: index * root.hourHeight
                width: scroller.width
                height: root.hourHeight
                Rectangle {
                    x: root.gutter
                    width: parent.width - root.gutter
                    height: 1
                    color: Theme.line
                }
                Txt {
                    visible: index > 0
                    x: Theme.s1
                    y: -height / 2
                    width: root.gutter - Theme.s2
                    horizontalAlignment: Text.AlignRight
                    text: Util.clockTime(new Date(2000, 0, 2, index).getTime())
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.NoWrap
                    Accessible.ignored: true
                }
            }
        }
        // day separators and the click targets of the columns
        Repeater {
            model: root.days
            delegate: Item {
                id: col
                required property int index
                required property double modelData
                x: root.gutter + index * root.columnWidth
                width: root.columnWidth
                height: scroller.contentHeight
                Rectangle {
                    width: 1
                    height: parent.height
                    color: Theme.line
                }
                Rectangle {
                    anchors.fill: parent
                    visible: Util.sameDay(col.modelData, root.now)
                    color: Qt.alpha(Theme.accent, 0.06)
                }
                Accessible.role: Accessible.Grouping
                Accessible.name: root.dayName(col.modelData)
                MouseArea {
                    anchors.fill: parent
                    onClicked: root.forceActiveFocus()
                    onDoubleClicked: mouse => root.createRequested(
                        col.modelData + G.yToMinutes(mouse.y, root.hourHeight, 30) * 60000)
                }
            }
        }
        // the appointments
        Repeater {
            id: blockList
            model: root.blocks
            delegate: Rectangle {
                id: block
                required property var modelData
                readonly property int shownIndex: modelData.index
                readonly property var event: root.shown[modelData.index]
                readonly property bool isCurrent: modelData.index === root.currentIndex
                readonly property real slot: root.columnWidth / modelData.cols
                x: root.gutter + modelData.day * root.columnWidth + modelData.col * slot + 1
                y: G.minutesToY(modelData.start, root.hourHeight) + 1
                width: slot - 2
                height: Math.max(Theme.px(18), G.minutesToY(modelData.end - modelData.start, root.hourHeight) - 2)
                radius: Theme.radiusS
                clip: true
                z: isCurrent ? 2 : 1
                color: Qt.tint(Theme.card, Qt.alpha(event.color, event.mirrored ? 0.10 : 0.22))
                border.width: isCurrent ? 3 : 1
                border.color: isCurrent ? Theme.focus : event.conflict >= 0 ? Theme.warn : Theme.line
                opacity: event.status === "free" ? 0.8 : 1
                Accessible.role: Accessible.ListItem
                Accessible.name: root.blockName(event)
                Accessible.description: [event.statusText, event.location].filter(s => s !== "").join(", ")
                Accessible.selectable: true
                Accessible.selected: isCurrent
                Rectangle {
                    width: Theme.px(5)
                    height: parent.height
                    color: block.event.color
                }
                Column {
                    x: Theme.px(9)
                    y: Theme.px(2)
                    width: parent.width - x - Theme.px(3)
                    Txt {
                        width: parent.width
                        text: (block.event.conflict >= 0 ? "! " : "") + block.event.titleText
                        font.pixelSize: Theme.fontSmall
                        font.bold: true
                        elide: Text.ElideRight
                        maximumLineCount: 1
                        wrapMode: Text.NoWrap
                        Accessible.ignored: true
                    }
                    Txt {
                        visible: block.height > Theme.px(38)
                        width: parent.width
                        text: block.event.timeText
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        elide: Text.ElideRight
                        maximumLineCount: 1
                        wrapMode: Text.NoWrap
                        Accessible.ignored: true
                    }
                }
                MouseArea {
                    anchors.fill: parent
                    onClicked: root.select(block.shownIndex)
                    onDoubleClicked: root.activated(block.event)
                }
            }
        }
        // the current time
        Item {
            visible: root.mark !== null
            x: root.gutter + (root.mark ? root.mark.day : 0) * root.columnWidth
            y: root.mark ? G.minutesToY(root.mark.minutes, root.hourHeight) : 0
            width: root.columnWidth
            height: 0
            z: 3
            Accessible.ignored: true
            Rectangle {
                y: -1
                width: parent.width
                height: 2
                color: Theme.danger
            }
            Rectangle {
                x: -width / 2
                y: -height / 2
                width: Theme.px(9)
                height: width
                radius: width / 2
                color: Theme.danger
            }
        }
    }

    Component.onCompleted: scrollToStart()
}
