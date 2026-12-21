.pragma library

// The maths of the date picker of the search filters (DateRangePicker.qml): calendar days as
// plain { y, m, d } objects (m is 1..12), text in the form 2026-01-31, and the local start and end
// of a day in milliseconds. Pure functions, no item and no clock: tst_search_filters.qml calls
// them directly. Only years in YEAR_MIN..YEAR_MAX are accepted, so a typo cannot make a range
// of thousands of years or a date the JSON number cannot carry.

const YEAR_MIN = 1970
const YEAR_MAX = 2999

function isLeap(y) {
    return (y % 4 === 0 && y % 100 !== 0) || y % 400 === 0
}

function daysInMonth(y, m) {
    return [31, isLeap(y) ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][m - 1]
}

function valid(date) {
    return !!date && Number.isInteger(date.y) && Number.isInteger(date.m) && Number.isInteger(date.d)
        && date.y >= YEAR_MIN && date.y <= YEAR_MAX && date.m >= 1 && date.m <= 12
        && date.d >= 1 && date.d <= daysInMonth(date.y, date.m)
}

function pad(n, width) {
    let s = String(n)
    while (s.length < width)
        s = "0" + s
    return s
}

function toIso(date) {
    return pad(date.y, 4) + "-" + pad(date.m, 2) + "-" + pad(date.d, 2)
}

// "2026-1-5" and " 2026-01-05 " both read; anything else (also an impossible day) is null.
function parseIso(text) {
    const m = /^\s*(\d{4})-(\d{1,2})-(\d{1,2})\s*$/.exec(String(text))
    if (!m)
        return null
    const date = { y: Number(m[1]), m: Number(m[2]), d: Number(m[3]) }
    return valid(date) ? date : null
}

function compare(a, b) {
    return (a.y - b.y) || (a.m - b.m) || (a.d - b.d)
}

// The day n days later (n may be negative), by the calendar and not by 24 hour steps.
function addDays(date, n) {
    const t = new Date(Date.UTC(date.y, date.m - 1, date.d + n))
    return clamp({ y: t.getUTCFullYear(), m: t.getUTCMonth() + 1, d: t.getUTCDate() })
}

// The same day n months later; the day is cut to the length of that month (31 Jan + 1 is 28 Feb).
function addMonths(date, n) {
    const index = date.y * 12 + (date.m - 1) + n
    const y = Math.floor(index / 12)
    const m = index - y * 12 + 1
    return clamp({ y: y, m: m, d: Math.min(date.d, daysInMonth(y, m)) })
}

// A date inside the accepted years: the first or the last day of them.
function clamp(date) {
    if (date.y < YEAR_MIN)
        return { y: YEAR_MIN, m: 1, d: 1 }
    if (date.y > YEAR_MAX)
        return { y: YEAR_MAX, m: 12, d: 31 }
    return date
}

// 0 for Monday .. 6 for Sunday.
function weekday(date) {
    return (new Date(Date.UTC(date.y, date.m - 1, date.d)).getUTCDay() + 6) % 7
}

// The 42 cells (6 weeks) of a month, the week starting on `firstDay` (0 Monday .. 6 Sunday):
// { y, m, d, inMonth }.
function monthCells(y, m, firstDay) {
    const first = { y: y, m: m, d: 1 }
    const lead = (weekday(first) - firstDay + 7) % 7
    const out = []
    for (let i = 0; i < 42; ++i) {
        const day = addDays(first, i - lead)
        out.push({ y: day.y, m: day.m, d: day.d, inMonth: day.y === y && day.m === m })
    }
    return out
}

// The first day of the week the cursor is in, and the last.
function weekStart(date, firstDay) {
    return addDays(date, -((weekday(date) - firstDay + 7) % 7))
}

function weekEnd(date, firstDay) {
    return addDays(weekStart(date, firstDay), 6)
}

// Local midnight at the start of the day, and the last millisecond of the day (the day after
// is the next local midnight, so a day with a clock change is 23 or 25 hours long).
function startMs(date) {
    return new Date(date.y, date.m - 1, date.d).getTime()
}

function endMs(date) {
    return new Date(date.y, date.m - 1, date.d + 1).getTime() - 1
}

function ofMs(ms) {
    const t = new Date(ms)
    return { y: t.getFullYear(), m: t.getMonth() + 1, d: t.getDate() }
}

// The two days in order: [first, last].
function ordered(a, b) {
    return compare(a, b) <= 0 ? [a, b] : [b, a]
}

// What two texts of a range come to: { error: "", from, to } with `from`/`to` a day or null for
// an empty text, or { error: "invalid" } for a text that is no date, or { error: "reversed" } when
// the start is after the end.
function readRange(fromText, toText) {
    const blank = t => String(t).trim() === ""
    const from = blank(fromText) ? null : parseIso(fromText)
    const to = blank(toText) ? null : parseIso(toText)
    if ((!blank(fromText) && !from) || (!blank(toText) && !to))
        return { error: "invalid", from: null, to: null }
    if (from && to && compare(from, to) > 0)
        return { error: "reversed", from: from, to: to }
    return { error: "", from: from, to: to }
}
