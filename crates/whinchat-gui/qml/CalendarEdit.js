.pragma library

// The form of an appointment (CalendarEventDialog.qml) and its conversion to and from the
// draft the core takes: pure functions of text and numbers, tested in tst_calendar_edit.qml.
// The core checks the draft again; these functions only give the form useful messages.

const DAY_MS = 86400000

function pad(n) {
    return n < 10 ? "0" + n : String(n)
}

// "2026-12-17" of a local day.
function dateText(ms) {
    const d = new Date(ms)
    return d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate())
}

// "09:30" of a local time.
function timeText(ms) {
    const d = new Date(ms)
    return pad(d.getHours()) + ":" + pad(d.getMinutes())
}

// [year, month (1-12), day] of "YYYY-MM-DD", or null when it is not a real date.
function parseDate(text) {
    const m = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(String(text).trim())
    if (!m)
        return null
    const y = Number(m[1]), mo = Number(m[2]), d = Number(m[3])
    const probe = new Date(Date.UTC(y, mo - 1, d))
    if (probe.getUTCFullYear() !== y || probe.getUTCMonth() !== mo - 1 || probe.getUTCDate() !== d)
        return null
    return [y, mo, d]
}

// Minutes since midnight of "HH:MM" (or "H:MM"), or -1.
function parseTime(text) {
    const m = /^([01]?\d|2[0-3]):([0-5]\d)$/.exec(String(text).trim())
    return m ? Number(m[1]) * 60 + Number(m[2]) : -1
}

// The draft of the form fields { title, location, allDay, startDate, startTime, endDate,
// endTime } as { ok: true, draft } or { ok: false, error } with `error` one of "title",
// "date", "time", "order". A timed appointment is in local time; an all-day one runs from the
// UTC midnight of its first day to the UTC midnight after its last day (the end date is the
// last day, inclusive).
function toDraft(f) {
    const title = String(f.title).trim()
    if (title === "" || /[\u0000-\u001f\u007f-\u009f]/.test(title))
        return { ok: false, error: "title" }
    const a = parseDate(f.startDate)
    const b = parseDate(f.endDate)
    if (!a || !b)
        return { ok: false, error: "date" }
    let startMs, endMs
    if (f.allDay) {
        startMs = Date.UTC(a[0], a[1] - 1, a[2])
        endMs = Date.UTC(b[0], b[1] - 1, b[2]) + DAY_MS
    } else {
        const s = parseTime(f.startTime), e = parseTime(f.endTime)
        if (s < 0 || e < 0)
            return { ok: false, error: "time" }
        startMs = new Date(a[0], a[1] - 1, a[2], Math.floor(s / 60), s % 60).getTime()
        endMs = new Date(b[0], b[1] - 1, b[2], Math.floor(e / 60), e % 60).getTime()
    }
    if (!(endMs > startMs))
        return { ok: false, error: "order" }
    return { ok: true, draft: { title: title, location: String(f.location).trim(), startMs: startMs, endMs: endMs, allDay: f.allDay } }
}

// The form fields for an appointment of the agenda JSON (all-day ones are UTC dates).
function fieldsOf(e) {
    if (e.allDay) {
        const last = new Date(Math.max(e.endMs - DAY_MS, e.startMs))
        const ymd = ms => { const d = new Date(ms); return d.getUTCFullYear() + "-" + pad(d.getUTCMonth() + 1) + "-" + pad(d.getUTCDate()) }
        return { title: e.title, location: e.location, allDay: true, startDate: ymd(e.startMs),
                 startTime: "09:00", endDate: ymd(last.getTime()), endTime: "10:00" }
    }
    return { title: e.title, location: e.location, allDay: false, startDate: dateText(e.startMs), startTime: timeText(e.startMs),
             endDate: dateText(e.endMs), endTime: timeText(e.endMs) }
}

// The fields of a new appointment on the local day of `ms`: the next full hour from `now` when
// it is today, else 09:00, one hour long.
function newFields(ms, now) {
    const d = new Date(ms)
    const n = new Date(now)
    let hour = 9
    if (d.getFullYear() === n.getFullYear() && d.getMonth() === n.getMonth() && d.getDate() === n.getDate())
        hour = Math.min(22, n.getHours() + 1)
    const day = dateText(ms)
    return { title: "", location: "", allDay: false, startDate: day, startTime: pad(hour) + ":00",
             endDate: day, endTime: pad(hour + 1) + ":00" }
}

// The id of an appointment as the core knows it is the one of the agenda JSON; the core
// strips the account. Whether a view row may be edited: its account allows it and it is not a
// block that mirrors another calendar.
function canEditEvent(e, editInfo) {
    const a = editInfo && editInfo[e.account]
    return !!a && a.editable === true && !e.mirrored && e.title !== ""
}
