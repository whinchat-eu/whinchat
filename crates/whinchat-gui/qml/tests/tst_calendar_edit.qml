import QtQuick
import QtTest
import "../CalendarEdit.js" as E

// The form of an appointment (CalendarEdit.js): text to draft and back. Pure functions.
TestCase {
    name: "CalendarEdit"

    function form(over) {
        return Object.assign({ title: "Planning", location: "Room 4", allDay: false, startDate: "2026-06-10", startTime: "09:30",
                               endDate: "2026-06-10", endTime: "10:15" }, over || {})
    }

    function test_dates_are_real_dates() {
        compare(E.parseDate("2026-06-10"), [2026, 6, 10])
        compare(E.parseDate(" 2026-6-1 "), [2026, 6, 1])
        compare(E.parseDate("2028-02-29"), [2028, 2, 29])
        verify(E.parseDate("2026-02-29") === null, "no 29th of February in 2026")
        verify(E.parseDate("2026-13-01") === null)
        verify(E.parseDate("2026-06-31") === null)
        verify(E.parseDate("10.06.2026") === null)
        verify(E.parseDate("") === null)
        verify(E.parseDate("2026-06-10T09:00") === null)
    }
    function test_times_are_hours_and_minutes() {
        compare(E.parseTime("09:30"), 570)
        compare(E.parseTime("9:05"), 545)
        compare(E.parseTime("23:59"), 1439)
        compare(E.parseTime("24:00"), -1)
        compare(E.parseTime("12:60"), -1)
        compare(E.parseTime("noon"), -1)
        compare(E.parseTime(""), -1)
    }
    function test_a_timed_form_becomes_a_local_time_draft() {
        const r = E.toDraft(form())
        verify(r.ok)
        compare(r.draft.title, "Planning")
        compare(r.draft.location, "Room 4")
        compare(r.draft.allDay, false)
        compare(r.draft.startMs, new Date(2026, 5, 10, 9, 30).getTime())
        compare(r.draft.endMs, new Date(2026, 5, 10, 10, 15).getTime())
    }
    function test_an_appointment_over_midnight_has_its_own_end_date() {
        const r = E.toDraft(form({ startTime: "22:00", endDate: "2026-06-11", endTime: "01:00" }))
        verify(r.ok)
        compare(r.draft.endMs - r.draft.startMs, 3 * 3600000 - (new Date(2026, 5, 11, 1).getTimezoneOffset() - new Date(2026, 5, 10, 22).getTimezoneOffset()) * 60000)
    }
    function test_an_all_day_form_runs_from_utc_midnight_to_the_utc_midnight_after_the_last_day() {
        const r = E.toDraft(form({ allDay: true, endDate: "2026-06-12" }))
        verify(r.ok)
        compare(r.draft.startMs, Date.UTC(2026, 5, 10))
        compare(r.draft.endMs, Date.UTC(2026, 5, 13))
        verify(r.draft.allDay)
        // one day: the last day is the first
        const one = E.toDraft(form({ allDay: true }))
        compare(one.draft.endMs - one.draft.startMs, 86400000)
    }
    function test_the_form_says_what_is_wrong() {
        compare(E.toDraft(form({ title: "" })).error, "title")
        compare(E.toDraft(form({ title: "   " })).error, "title")
        compare(E.toDraft(form({ title: "a\nb" })).error, "title")
        compare(E.toDraft(form({ title: "a\u0007" })).error, "title")
        compare(E.toDraft(form({ startDate: "tomorrow" })).error, "date")
        compare(E.toDraft(form({ endDate: "2026-02-30" })).error, "date")
        compare(E.toDraft(form({ startTime: "9am" })).error, "time")
        compare(E.toDraft(form({ endTime: "" })).error, "time")
        compare(E.toDraft(form({ endTime: "09:30" })).error, "order")
        compare(E.toDraft(form({ endTime: "08:00" })).error, "order")
        compare(E.toDraft(form({ allDay: true, endDate: "2026-06-09" })).error, "order")
        // all-day ignores the times
        verify(E.toDraft(form({ allDay: true, startTime: "x", endTime: "y" })).ok)
    }
    function test_the_title_is_trimmed_and_text_is_kept_as_typed() {
        const r = E.toDraft(form({ title: "  a,b;c \\ \"q\" <b>x</b> ä\u{1F600}  ", location: " Room; 4 " }))
        verify(r.ok)
        compare(r.draft.title, "a,b;c \\ \"q\" <b>x</b> ä\u{1F600}")
        compare(r.draft.location, "Room; 4")
    }
    function test_an_appointment_gives_its_form_back() {
        const timed = { title: "Review", location: "Room 1", allDay: false, startMs: new Date(2026, 5, 10, 14, 0).getTime(),
                        endMs: new Date(2026, 5, 10, 15, 30).getTime() }
        const f = E.fieldsOf(timed)
        compare(f.startDate, "2026-06-10")
        compare(f.startTime, "14:00")
        compare(f.endTime, "15:30")
        const back = E.toDraft(f).draft
        compare(back.startMs, timed.startMs)
        compare(back.endMs, timed.endMs)
        const day = { title: "Trip", location: "", allDay: true, startMs: Date.UTC(2026, 5, 10), endMs: Date.UTC(2026, 5, 12) }
        const g = E.fieldsOf(day)
        compare(g.startDate, "2026-06-10")
        compare(g.endDate, "2026-06-11", "the last day, inclusive")
        const again = E.toDraft(g).draft
        compare(again.startMs, day.startMs)
        compare(again.endMs, day.endMs)
    }
    function test_a_new_appointment_starts_at_the_next_hour_today_else_at_nine() {
        const now = new Date(2026, 5, 10, 13, 20).getTime()
        const today = E.newFields(new Date(2026, 5, 10, 8, 0).getTime(), now)
        compare([today.startTime, today.endTime], ["14:00", "15:00"])
        const later = E.newFields(new Date(2026, 5, 12, 8, 0).getTime(), now)
        compare([later.startDate, later.startTime, later.endTime], ["2026-06-12", "09:00", "10:00"])
        const night = E.newFields(now, new Date(2026, 5, 10, 23, 30).getTime())
        compare(night.startTime, "22:00", "stays inside the day")
        compare(today.title, "")
    }
    function test_only_allowed_own_appointments_can_be_edited() {
        const info = { "a": { editable: true }, "b": { editable: false } }
        verify(E.canEditEvent({ account: "a", mirrored: false, title: "x" }, info))
        verify(!E.canEditEvent({ account: "b", mirrored: false, title: "x" }, info))
        verify(!E.canEditEvent({ account: "c", mirrored: false, title: "x" }, info))
        verify(!E.canEditEvent({ account: "a", mirrored: true, title: "x" }, info))
        verify(!E.canEditEvent({ account: "a", mirrored: false, title: "" }, info), "a hidden title")
    }
}
