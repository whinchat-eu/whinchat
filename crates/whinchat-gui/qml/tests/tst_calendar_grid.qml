import QtQuick
import QtTest
import "../CalendarGrid.js" as G

// The layout maths of the week grid (CalendarGrid.js): pure functions, no item. Dates are built
// in the local time zone, so the tests hold in every zone.
TestCase {
    name: "CalendarGrid"

    function at(day, h, m) { return new Date(2026, 5, day, h, m || 0).getTime() }
    function ev(day, h1, m1, day2, h2, m2) { return { startMs: at(day, h1, m1), endMs: at(day2, h2, m2), allDay: false } }
    function item(s, e) { return { start: s, end: e } }
    function byStart(list) { return list.slice().sort((a, b) => a.start - b.start || a.end - b.end) }

    function test_overlapping_items_share_columns() {
        // A 9-10 and B 9:30-10:30 overlap; C starts when A ends and takes A's column.
        const r = byStart(G.columns([item(540, 600), item(570, 630), item(600, 660)]))
        compare(r.map(x => x.col), [0, 1, 0])
        compare(r.map(x => x.cols), [2, 2, 2])
    }
    function test_items_that_only_touch_are_not_side_by_side() {
        const r = byStart(G.columns([item(540, 600), item(600, 660)]))
        compare(r.map(x => x.cols), [1, 1])
        compare(r.map(x => x.col), [0, 0])
    }
    function test_groups_are_independent() {
        const r = byStart(G.columns([item(540, 600), item(570, 630), item(780, 840)]))
        compare(r.map(x => x.cols), [2, 2, 1])
        compare(r[2].col, 0)
    }
    function test_a_chain_of_overlaps_is_one_group() {
        // A 9-12, B 9-10, C 11-12: B and C do not overlap each other but both overlap A.
        const r = byStart(G.columns([item(540, 720), item(540, 600), item(660, 720)]))
        compare(r.map(x => x.cols), [2, 2, 2])
        compare(r.map(x => x.col).sort(), [0, 1, 1])
    }
    function test_three_at_once_need_three_columns() {
        const r = G.columns([item(540, 600), item(540, 600), item(540, 600)])
        compare(r.map(x => x.cols), [3, 3, 3])
        compare(r.map(x => x.col).sort(), [0, 1, 2])
    }
    function test_no_items_no_columns() {
        compare(G.columns([]).length, 0)
    }

    function test_a_timed_event_is_clipped_to_the_day() {
        const d0 = at(10, 0), d1 = at(11, 0)
        const e = ev(10, 9, 30, 10, 11, 0)
        const c = G.clip(e, d0, d1)
        compare(c.start, 570)
        compare(c.end, 660)
        verify(G.clip(e, at(11, 0), at(12, 0)) === null, "another day")
    }
    function test_an_event_over_midnight_is_in_both_days() {
        const e = ev(10, 22, 0, 11, 2, 0)
        const first = G.clip(e, at(10, 0), at(11, 0))
        const second = G.clip(e, at(11, 0), at(12, 0))
        compare(first.start, 1320)
        compare(first.end, 1440)
        compare(second.start, 0)
        compare(second.end, 120)
        verify(G.clip(e, at(12, 0), at(13, 0)) === null)
    }
    function test_a_short_event_gets_its_minimum_length() {
        const c = G.clip(ev(10, 9, 0, 10, 9, 5), at(10, 0), at(11, 0))
        compare(c.end - c.start, G.MIN_MINUTES)
        const zero = G.clip(ev(10, 9, 0, 10, 9, 0), at(10, 0), at(11, 0))
        compare(zero.end - zero.start, G.MIN_MINUTES)
        // late in the evening the block stays inside the day
        const late = G.clip(ev(10, 23, 50, 10, 23, 55), at(10, 0), at(11, 0))
        compare(late.end, 1440)
        verify(late.start < late.end)
    }
    function test_all_day_events_are_not_timed() {
        verify(G.clip({ startMs: Date.UTC(2026, 5, 10), endMs: Date.UTC(2026, 5, 11), allDay: true }, at(10, 0), at(11, 0)) === null)
    }
    function test_layout_of_a_day_keeps_the_index() {
        const events = [ev(10, 14, 0, 10, 15, 30), ev(11, 9, 0, 11, 10, 0), ev(10, 14, 30, 10, 16, 0)]
        const r = G.layoutDay(events, at(10, 0), at(11, 0))
        compare(r.length, 2)
        compare(r.map(x => x.index), [0, 2])
        compare(r.map(x => x.cols), [2, 2])
        compare(r.map(x => x.col), [0, 1])
    }

    function test_all_day_dates_are_the_utc_date_whatever_the_zone() {
        const b = G.dayBounds({ startMs: Date.UTC(2026, 5, 10), endMs: Date.UTC(2026, 5, 12), allDay: true })
        compare(b[0], at(10, 0))
        compare(b[1], at(12, 0))
        // an all-day event without a length covers one day
        const one = G.dayBounds({ startMs: Date.UTC(2026, 5, 10), endMs: Date.UTC(2026, 5, 10), allDay: true })
        compare(one[1], at(11, 0))
    }
    function test_all_day_bars_span_the_days_and_get_rows() {
        const days = G.dayList(at(8, 0), 7)
        const day = (a, b) => ({ startMs: Date.UTC(2026, 5, a), endMs: Date.UTC(2026, 5, b), allDay: true })
        const events = [day(9, 11), day(10, 11), day(14, 16), ev(9, 9, 0, 9, 10, 0), day(1, 3)]
        const r = G.allDayBars(events, days)
        compare(r.bars.length, 3, "the timed one and the one before the week are left out")
        compare(r.lanes, 2)
        const wide = r.bars.find(b => b.index === 0)
        compare([wide.first, wide.last, wide.lane], [1, 2, 0])
        const narrow = r.bars.find(b => b.index === 1)
        compare([narrow.first, narrow.last, narrow.lane], [2, 2, 1])
        // a bar that runs past the end is cut at the last day
        const cut = r.bars.find(b => b.index === 2)
        compare([cut.first, cut.last, cut.lane], [6, 6, 0])
    }
    function test_an_all_day_bar_before_the_period_starts_at_the_first_day() {
        const days = G.dayList(at(8, 0), 7)
        const r = G.allDayBars([{ startMs: Date.UTC(2026, 5, 6), endMs: Date.UTC(2026, 5, 10), allDay: true }], days)
        compare([r.bars[0].first, r.bars[0].last], [0, 1])
    }
    function test_no_days_no_bars() {
        const r = G.allDayBars([{ startMs: 0, endMs: 1, allDay: true }], [])
        compare(r.lanes, 0)
    }

    function test_the_current_time_line() {
        const days = G.dayList(at(8, 0), 7)
        const m = G.nowMark(at(10, 13, 30), days)
        compare(m.day, 2)
        compare(m.minutes, 13 * 60 + 30)
        verify(G.nowMark(at(20, 8, 0), days) === null, "not in this week")
        verify(G.nowMark(at(7, 23, 59), days) === null)
    }
    function test_pixels_and_minutes() {
        compare(G.minutesToY(90, 40), 60)
        compare(G.yToMinutes(60, 40, 15), 90)
        compare(G.yToMinutes(61, 40, 30), 90, "rounded to the step")
        compare(G.yToMinutes(-50, 40, 15), 0)
        compare(G.yToMinutes(5000, 40, 15), 1440)
    }
    function test_the_selection_stays_in_the_list() {
        compare(G.stepIndex(0, -1, 5), 0)
        compare(G.stepIndex(4, 1, 5), 4)
        compare(G.stepIndex(-1, 1, 5), 0)
        compare(G.stepIndex(2, 1, 0), -1)
    }
    function test_the_grid_opens_an_hour_before_the_first_event() {
        const days = G.dayList(at(8, 0), 7)
        compare(G.initialMinutes([ev(10, 9, 30, 10, 10, 0), ev(9, 14, 0, 9, 15, 0)], days, at(1, 0)), 8 * 60)
        compare(G.initialMinutes([], days, at(1, 0)), 7 * 60, "the working day")
        compare(G.initialMinutes([], days, at(9, 15, 0)), 14 * 60, "around now")
        compare(G.initialMinutes([ev(10, 0, 10, 10, 1, 0)], days, at(1, 0)), 0)
    }
}
