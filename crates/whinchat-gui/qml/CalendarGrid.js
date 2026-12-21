.pragma library

// The layout maths of the week grid of the calendar (CalendarWeekGrid.qml). Pure functions of
// numbers, dates and the event objects of the agenda JSON ({ startMs, endMs, allDay, ... }); no
// item, no clock: the tests (tst_calendar.qml) call them directly. Times are positioned by the
// wall clock of the local time zone (hours and minutes since local midnight), so a day with a
// clock change still shows 00:00 at the top and 24:00 at the bottom.

const MINUTES_PER_DAY = 1440
// An appointment shorter than this is laid out (and drawn) as if it lasted this long, so that
// short ones stay visible and do not hide each other.
const MIN_MINUTES = 30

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

// The local days of a period: local midnights.
function dayList(anchor, count) {
    const out = []
    for (let n = 0; n < count; ++n)
        out.push(addDays(anchor, n))
    return out
}

// Minutes since local midnight on the wall clock.
function wallMinutes(ms) {
    const d = new Date(ms)
    return d.getHours() * 60 + d.getMinutes() + d.getSeconds() / 60
}

// The days an event covers as local midnights [first, end). All-day events are dates, not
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

// The part of a timed event that lies on the day [d0, d1) as { start, end } in minutes since
// the start of the day (0 to 1440), or null when it does not touch the day. The end is at
// least `start + minMinutes` (but never beyond the day).
function clip(e, d0, d1, minMinutes) {
    const b = dayBounds(e)
    if (e.allDay || !(b[0] < d1 && b[1] > d0))
        return null
    const min = minMinutes === undefined ? MIN_MINUTES : minMinutes
    const start = b[0] <= d0 ? 0 : wallMinutes(b[0])
    let end = b[1] >= d1 ? MINUTES_PER_DAY : wallMinutes(b[1])
    // A zero length, or a clock change that turns the end before the start.
    end = Math.max(end, Math.min(start + min, MINUTES_PER_DAY))
    return { start: Math.min(start, MINUTES_PER_DAY - 1), end: Math.min(end, MINUTES_PER_DAY) }
}

// Side by side columns for the timed events of one day. `items` are objects with
// { start, end } in minutes (from clip()); returns the same objects with `col` (0-based) and
// `cols` (how many columns the group of overlapping items needs), in start order. Items that
// overlap, directly or through others, share one group and one column count; an item that
// starts when another ends does not overlap it. shortcut: no widening of an item into free
// columns on its right, upgrade when blocks look too narrow.
function columns(items) {
    const sorted = items.slice().sort((a, b) => a.start - b.start || b.end - a.end)
    let group = []
    let ends = []
    let groupEnd = -1
    const close = () => {
        for (const it of group)
            it.cols = ends.length
        group = []
        ends = []
        groupEnd = -1
    }
    for (const it of sorted) {
        if (group.length > 0 && it.start >= groupEnd)
            close()
        let col = ends.findIndex(end => end <= it.start)
        if (col < 0) {
            col = ends.length
            ends.push(it.end)
        } else {
            ends[col] = it.end
        }
        it.col = col
        group.push(it)
        groupEnd = Math.max(groupEnd, it.end)
    }
    close()
    return sorted
}

// The timed events of one day laid out: [{ index, start, end, col, cols }] where `index` is the
// position in `events`.
function layoutDay(events, d0, d1, minMinutes) {
    const items = []
    events.forEach((e, index) => {
        const c = clip(e, d0, d1, minMinutes)
        if (c)
            items.push({ index: index, start: c.start, end: c.end, col: 0, cols: 1 })
    })
    return columns(items)
}

// The all-day events over a list of days (local midnights, consecutive): one bar per event,
// [{ index, first, last, lane }] with the day indexes it spans in the list and the row of the
// strip it sits in; bars that share a day get different rows. `lanes` is the number of rows.
function allDayBars(events, days) {
    const bars = []
    if (days.length === 0)
        return { bars: bars, lanes: 0 }
    const end = addDays(days[days.length - 1], 1)
    events.forEach((e, index) => {
        if (!e.allDay)
            return
        const b = dayBounds(e)
        if (!(b[0] < end && b[1] > days[0]))
            return
        let first = 0
        while (first < days.length - 1 && addDays(days[first], 1) <= b[0])
            first += 1
        let last = first
        while (last < days.length - 1 && days[last + 1] < b[1])
            last += 1
        bars.push({ index: index, first: first, last: last, lane: 0 })
    })
    bars.sort((a, b) => a.first - b.first || b.last - a.last)
    const laneEnds = []
    for (const bar of bars) {
        let lane = laneEnds.findIndex(e => e < bar.first)
        if (lane < 0)
            lane = laneEnds.length
        laneEnds[lane] = bar.last
        bar.lane = lane
    }
    return { bars: bars, lanes: laneEnds.length }
}

// Where the current-time line goes: { day, minutes } for the day of `days` that holds `now`,
// or null when none does.
function nowMark(now, days) {
    for (let i = 0; i < days.length; ++i) {
        if (now >= days[i] && now < addDays(days[i], 1))
            return { day: i, minutes: wallMinutes(now) }
    }
    return null
}

// Pixels from the top of the grid for a time in minutes.
function minutesToY(minutes, hourHeight) {
    return minutes / 60 * hourHeight
}

// The time in minutes at pixel `y` of the grid, rounded to `step` minutes and kept in the day.
function yToMinutes(y, hourHeight, step) {
    const m = Math.round(y / hourHeight * 60 / step) * step
    return Math.max(0, Math.min(MINUTES_PER_DAY, m))
}

// The event the keys move to: the position in `order` (a list of events in time order) after
// `current` moved by `delta`, kept inside the list. -1 for an empty list.
function stepIndex(current, delta, count) {
    if (count <= 0)
        return -1
    return Math.max(0, Math.min(count - 1, current + delta))
}

// The minute to scroll the grid to when it opens: an hour before the first timed event of the
// shown days, else the working day (07:00). Within 0 to 1440 - the visible part.
function initialMinutes(events, days, now) {
    let first = -1
    if (days.length > 0) {
        const end = addDays(days[days.length - 1], 1)
        for (const e of events) {
            if (e.allDay || !(e.startMs < end && e.endMs > days[0]))
                continue
            const m = wallMinutes(Math.max(e.startMs, days[0]))
            first = first < 0 ? m : Math.min(first, m)
        }
    }
    const mark = nowMark(now, days)
    const at = first >= 0 ? first : (mark ? mark.minutes : 8 * 60)
    return Math.max(0, Math.floor((at - 60) / 60) * 60)
}
