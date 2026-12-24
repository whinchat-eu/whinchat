import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"
import "../DateGrid.js" as G

// The filters of the global search: the date grid maths, the date range picker (typing, mouse and
// keys), the people and attachment filters, and what `filtersJson` carries for each.
Item {
    id: top
    width: 700; height: 900
    property int jumps: 0
    // The window shortcut of Main.qml and ChatWindow.qml (to the first unread message).
    Shortcut { sequence: "Shift+PgUp"; onActivated: top.jumps++ }
    DateRangePicker { id: picker; width: 320 }
    SearchFilters { id: filters; x: 340; width: 320; expanded: true }
    SearchResults { id: results; x: 0; y: 560; width: 300; height: 300 }

    TestCase {
        name: "SearchFilters"; when: windowShown

        function init() {
            App.language = "en"
            App.init()
            picker.clear()
            picker.cursor = { y: 2026, m: 2, d: 10 }
            filters.reset()
            filters.expanded = true
            results.height = 300
            App.convSearchJson = ""
            App.searchJson = ""
        }
        function find(item, pred) {
            for (const c of item.children) {
                if (pred(c)) return c
                const r = find(c, pred)
                if (r) return r
            }
            return null
        }
        function chip(label) {
            return find(filters, c => c.label === label && c.toggledTo !== undefined)
        }
        function day(iso, where) {
            // The grid lays its cells out lazily: a click before that lands on another cell.
            wait(30)
            return find(where || picker, c => c.objectName === "day-" + iso)
        }
        function json() { return JSON.parse(filters.filtersJson) }
        function ms(y, m, d, h, mi, s, milli) { return new Date(y, m - 1, d, h, mi, s, milli).getTime() }

        // The part of `item` that can be seen inside `results`: its bottom, cut by clipping parents.
        function shownBottom(item) {
            let bottom = item.mapToItem(results, 0, item.height).y
            for (let p = item.parent; p && p !== results; p = p.parent)
                if (p.clip)
                    bottom = Math.min(bottom, p.mapToItem(results, 0, p.height).y)
            return bottom
        }
        // P12: the open filter bar in a low sidebar ran over the accounts row and out of the window.
        function test_an_open_filter_bar_stays_inside_a_low_pane() {
            results.filters.expanded = true
            wait(50)
            verify(results.filters.implicitHeight > results.height, "the test needs a bar taller than the pane")
            const bottom = shownBottom(results.filters)
            verify(bottom <= results.height + 1, bottom + " > " + results.height)
            // The keyboard reaches the last field, and it is scrolled into sight.
            results.filters.personField.forceActiveFocus()
            wait(50)
            const field = results.filters.personField
            const top = field.mapToItem(results, 0, 0).y
            verify(top >= 0 && shownBottom(field) - top >= field.height - 1, "the person field is in view")
            results.filters.expanded = false
        }

        // P12: many matching conversations in a low sidebar pushed the list over the accounts row.
        function test_many_conversation_hits_stay_inside_a_low_pane() {
            const hits = []
            for (let i = 0; i < 12; i++)
                hits.push({ accountId: "a", convId: "c" + i, accountName: "Demo", accountColor: "#2563eb",
                            accountAbbr: "DA", title: "Synthetic room " + i, fromServer: false })
            App.searchJson = JSON.stringify({ query: "room", building: false, total: 0, hits: [] })
            App.convSearchJson = JSON.stringify({ query: "room", running: false, server: true, asked: false, hits: hits })
            results.height = 220
            wait(50)
            for (const it of [results.filters, results.hitView]) {
                const bottom = shownBottom(it)
                verify(bottom <= results.height + 1, String(it) + ": " + bottom + " > " + results.height)
            }
            // Every child of the column is drawn inside the pane.
            const column = results.hitView.parent
            for (const c of column.children) {
                if (!c.visible) continue
                const bottom = shownBottom(c)
                verify(bottom <= results.height + 1, String(c) + ": " + bottom + " > " + results.height)
            }
            results.height = 300
            App.convSearchJson = ""
            App.searchJson = ""
        }

        // ---- DateGrid.js ----
        function test_dates_are_read_strictly() {
            compare(G.parseIso("2026-01-31"), { y: 2026, m: 1, d: 31 })
            compare(G.parseIso(" 2026-1-5 "), { y: 2026, m: 1, d: 5 })
            compare(G.parseIso("2024-02-29"), { y: 2024, m: 2, d: 29 })
            for (const bad of ["", "abc", "2026-02-30", "2025-02-29", "2026-13-01", "2026-00-10", "2026-01-00",
                               "1969-12-31", "3000-01-01", "26-01-01", "2026/01/01", "2026-01-01x", "20260101",
                               "2026-01-01\n2026-01-02", "-2026-01-01", "٢٠٢٦-٠١-٠١"])
                compare(G.parseIso(bad), null, "[" + bad + "]")
            compare(G.toIso({ y: 2026, m: 3, d: 4 }), "2026-03-04")
        }
        function test_days_and_months_move_by_the_calendar() {
            compare(G.addDays({ y: 2026, m: 12, d: 31 }, 1), { y: 2027, m: 1, d: 1 })
            compare(G.addDays({ y: 2026, m: 3, d: 1 }, -1), { y: 2026, m: 2, d: 28 })
            compare(G.addDays({ y: 2024, m: 3, d: 1 }, -1), { y: 2024, m: 2, d: 29 })
            compare(G.addMonths({ y: 2026, m: 1, d: 31 }, 1), { y: 2026, m: 2, d: 28 })
            compare(G.addMonths({ y: 2026, m: 1, d: 15 }, -1), { y: 2025, m: 12, d: 15 })
            compare(G.addMonths({ y: 2026, m: 11, d: 5 }, 14), { y: 2028, m: 1, d: 5 })
            // The ends of the accepted years hold.
            compare(G.addDays({ y: 1970, m: 1, d: 1 }, -1), { y: 1970, m: 1, d: 1 })
            compare(G.addMonths({ y: 2999, m: 12, d: 31 }, 1), { y: 2999, m: 12, d: 31 })
            compare(G.addDays({ y: 2999, m: 12, d: 31 }, 100000), { y: 2999, m: 12, d: 31 })
        }
        function test_the_month_grid_has_six_weeks_that_start_on_the_chosen_day() {
            for (const first of [0, 6]) {
                const cells = G.monthCells(2026, 2, first)
                compare(cells.length, 42)
                compare(G.weekday(cells[0]), first)
                compare(cells.filter(c => c.inMonth).length, 28)
                compare(cells.filter(c => c.inMonth)[0].d, 1)
            }
            // 1 February 2026 is a Sunday: with Monday first there are six days before it.
            compare(G.monthCells(2026, 2, 0).findIndex(c => c.inMonth), 6)
            compare(G.monthCells(2026, 2, 6).findIndex(c => c.inMonth), 0)
            compare(G.weekStart({ y: 2026, m: 2, d: 11 }, 0), { y: 2026, m: 2, d: 9 })
            compare(G.weekEnd({ y: 2026, m: 2, d: 11 }, 0), { y: 2026, m: 2, d: 15 })
        }
        function test_a_day_runs_from_local_midnight_to_the_last_millisecond() {
            const d = { y: 2026, m: 6, d: 15 }
            compare(G.startMs(d), ms(2026, 6, 15, 0, 0, 0, 0))
            compare(G.endMs(d), ms(2026, 6, 15, 23, 59, 59, 999))
            compare(G.endMs(d) + 1, G.startMs({ y: 2026, m: 6, d: 16 }))
            compare(G.ofMs(ms(2026, 6, 15, 13, 0, 0, 0)), d)
        }
        function test_a_range_of_texts_is_valid_or_says_why_not() {
            compare(G.readRange("", "").error, "")
            compare(G.readRange("2026-01-01", "").error, "")
            compare(G.readRange("", "2026-01-01").to, { y: 2026, m: 1, d: 1 })
            compare(G.readRange("2026-01-01", "2026-01-01").error, "")
            compare(G.readRange("2026-01-02", "2026-01-01").error, "reversed")
            compare(G.readRange("2026-01-0", "").error, "invalid")
            compare(G.readRange("2026-01-01", "tomorrow").error, "invalid")
            compare(G.readRange("1000-01-01", "2026-01-01").error, "invalid")
            compare(G.ordered({ y: 2026, m: 5, d: 2 }, { y: 2026, m: 1, d: 9 }), [{ y: 2026, m: 1, d: 9 }, { y: 2026, m: 5, d: 2 }])
        }

        // ---- the picker ----
        function test_typed_days_make_the_range_and_a_single_day_is_a_range() {
            picker.fromField.text = "2026-02-03"
            picker.fromField.textEdited()
            compare(picker.fromMs, ms(2026, 2, 3, 0, 0, 0, 0))
            compare(picker.toMs, 0, "no end: no limit on that side")
            picker.toField.text = "2026-02-03"
            picker.toField.textEdited()
            compare(picker.toMs, ms(2026, 2, 3, 23, 59, 59, 999))
            compare(picker.error, "")
        }
        function test_a_reversed_or_wrong_range_does_not_apply_and_says_so() {
            picker.fromField.text = "2026-02-03"; picker.fromField.textEdited()
            picker.toField.text = "2026-02-05"; picker.toField.textEdited()
            const from = picker.fromMs, to = picker.toMs
            picker.toField.text = "2026-02-01"; picker.toField.textEdited()
            compare(picker.error, "reversed")
            compare(picker.fromMs, from)
            compare(picker.toMs, to, "the last good range stays")
            verify(find(picker, c => c.text === "The start is after the end. The dates are not applied.").visible)
            picker.toField.text = "2026-02-30"; picker.toField.textEdited()
            compare(picker.error, "invalid")
            verify(find(picker, c => c.text === "Enter the days as year-month-day, for example 2026-01-31.").visible)
            picker.toField.text = "2026-02-06"; picker.toField.textEdited()
            compare(picker.error, "")
            compare(picker.toMs, ms(2026, 2, 6, 23, 59, 59, 999))
        }
        function test_two_clicks_pick_a_range_in_either_order() {
            mouseClick(day("2026-02-12"))
            compare(picker.fromField.text, "2026-02-12")
            compare(picker.toField.text, "2026-02-12")
            verify(picker.anchor !== null)
            mouseClick(day("2026-02-09"))
            compare(picker.fromField.text, "2026-02-09")
            compare(picker.toField.text, "2026-02-12")
            compare(picker.anchor, null)
            compare(picker.fromMs, ms(2026, 2, 9, 0, 0, 0, 0))
            compare(picker.toMs, ms(2026, 2, 12, 23, 59, 59, 999))
            // The next click starts a new range.
            mouseClick(day("2026-02-20"))
            compare(picker.fromField.text, "2026-02-20")
            compare(picker.toField.text, "2026-02-20")
        }
        function test_the_keys_move_the_cursor_and_enter_picks() {
            picker.grid.forceActiveFocus()
            compare(picker.cursor, { y: 2026, m: 2, d: 10 })
            keyClick(Qt.Key_Right)
            compare(picker.cursor.d, 11)
            keyClick(Qt.Key_Left); keyClick(Qt.Key_Left)
            compare(picker.cursor.d, 9)
            keyClick(Qt.Key_Down)
            compare(picker.cursor.d, 16)
            keyClick(Qt.Key_Up); keyClick(Qt.Key_Up)
            compare(picker.cursor.d, 2)
            keyClick(Qt.Key_Up)
            compare(picker.cursor, { y: 2026, m: 1, d: 26 }, "into the month before")
            keyClick(Qt.Key_PageDown)
            compare(picker.cursor, { y: 2026, m: 2, d: 26 })
            top.jumps = 0
            keyClick(Qt.Key_PageUp, Qt.ShiftModifier)
            compare(picker.cursor, { y: 2025, m: 2, d: 26 })
            compare(top.jumps, 0, "the grid keeps Shift+Page Up from the window shortcut")
            keyClick(Qt.Key_PageDown, Qt.ShiftModifier)
            compare(picker.cursor, { y: 2026, m: 2, d: 26 })
            keyClick(Qt.Key_PageUp, Qt.ShiftModifier)
            compare(picker.cursor, { y: 2025, m: 2, d: 26 })
            keyClick(Qt.Key_Home)
            compare(G.weekday(picker.cursor), picker.firstDay)
            keyClick(Qt.Key_End)
            compare(G.weekday(picker.cursor), (picker.firstDay + 6) % 7)
            picker.cursor = { y: 2026, m: 2, d: 10 }
            keyClick(Qt.Key_Return)
            compare(picker.fromField.text, "2026-02-10")
            keyClick(Qt.Key_Right); keyClick(Qt.Key_Right)
            keyClick(Qt.Key_Space)
            compare(picker.toField.text, "2026-02-12")
            compare(picker.fromMs, ms(2026, 2, 10, 0, 0, 0, 0))
            compare(picker.toMs, ms(2026, 2, 12, 23, 59, 59, 999))
        }
        function test_the_month_buttons_and_the_clear_button_work_and_cells_are_named() {
            const next = find(picker, c => c.objectName === "nextMonth")
            const prev = find(picker, c => c.objectName === "prevMonth")
            mouseClick(next)
            compare(picker.cursor.m, 3)
            mouseClick(prev); mouseClick(prev)
            compare(picker.cursor.m, 1)
            verify(next.Accessible.name !== "")
            verify(day("2026-01-15").Accessible.name.indexOf("2026") >= 0, "a long date for a screen reader")
            picker.fromField.text = "2026-01-02"; picker.fromField.textEdited()
            verify(picker.fromMs > 0)
            mouseClick(find(picker, c => c.objectName === "clearDates"))
            compare(picker.fromMs, 0)
            compare(picker.fromField.text, "")
        }

        // ---- the filter bar ----
        function test_a_custom_range_and_the_presets_reach_the_filters() {
            compare(json().fromMs, 0)
            filters.range = "week"
            verify(Math.abs(json().fromMs - (Date.now() - 7 * 86400000)) < 5000)
            compare(json().toMs, 0)
            filters.range = "custom"
            filters.datePicker.cursor = { y: 2026, m: 2, d: 10 }
            tryVerify(() => filters.datePicker.visible && day("2026-02-09", filters.datePicker).width > 0 && filters.datePicker.grid.width > 0)
            waitForRendering(filters.datePicker)
            mouseClick(day("2026-02-09", filters.datePicker))
            mouseClick(day("2026-02-12", filters.datePicker))
            compare(json().fromMs, ms(2026, 2, 9, 0, 0, 0, 0))
            compare(json().toMs, ms(2026, 2, 12, 23, 59, 59, 999))
            verify(filters.datePicker.visible)
            filters.range = "any"
            compare(json().fromMs, 0)
            compare(json().toMs, 0)
            verify(!filters.datePicker.visible)
        }
        function test_attachment_kinds_are_one_choice_and_imply_an_attachment() {
            compare(json().hasAttachment, false)
            mouseClick(chip("With attachment"))
            compare(json().hasAttachment, true)
            compare(json().attachmentKind, "")
            mouseClick(chip("Images"))
            compare(json().hasAttachment, true)
            compare(json().attachmentKind, "image")
            verify(!chip("With attachment").on, "one choice")
            mouseClick(chip("Images"))
            compare(json().hasAttachment, false)
            compare(json().attachmentKind, "")
            compare(filters.active, 0)
        }
        function test_people_are_picked_by_account_and_id() {
            App.accounts = [{ accountId: "corp:alpha", label: "Alpha", color: "#336699", abbr: "A" },
                            { accountId: "corp:beta", label: "Beta", color: "#993366", abbr: "B" }]
            App.convs = [App.conv("corp:alpha", "c1", "Team", "group", "", 1, 0, false),
                         App.conv("corp:beta", "c1", "Team", "group", "", 1, 0, false)]
            const now = Date.now()
            App.history = {
                "corp:alpha|c1": [{ id: "a1", sender: "Ada Lovelace", senderId: "u-ada", text: "x", sentAtMs: now, fromMe: false },
                                  { id: "a2", sender: "Ada Lovelace", senderId: "u-ada", text: "y", sentAtMs: now, fromMe: false }],
                "corp:beta|c1": [{ id: "b1", sender: "Ada Lovelace", senderId: "ada-b", text: "z", sentAtMs: now, fromMe: false }]
            }
            filters.personField.forceActiveFocus()
            verify(filters.offered.length === 2, "two people, though one name")
            filters.personField.text = "lovelace"
            compare(filters.offered.length, 2)
            filters.personField.text = "nobody"
            compare(filters.offered.length, 0)
            filters.personField.text = "ada"
            compare(filters.offered[0].messages, 2, "the most active first")
            filters.addPerson(filters.offered[0])
            compare(filters.people.length, 1)
            compare(filters.offered.length, 1, "a person already chosen is not offered again")
            compare(filters.personField.text, "")
            compare(json().people, [{ accountId: "corp:alpha", person: "u-ada" }])
            compare(filters.active, 1)
            filters.addPerson(filters.offered[0])
            compare(json().people.length, 2)
            // A person of the filter search the mock history by id, not by name.
            App.search("needle", "{}")
            filters.removePerson(filters.people[0].id)
            compare(json().people, [{ accountId: "corp:beta", person: "ada-b" }])
            filters.reset()
            compare(filters.people.length, 0)
            compare(json().people, [])
        }
        function test_the_mock_search_honours_every_filter() {
            const now = Date.now()
            App.accounts = [{ accountId: "corp:alpha", label: "Alpha", color: "#336699", abbr: "A" }]
            App.convs = [App.conv("corp:alpha", "c1", "Team", "group", "", 1, 0, false)]
            App.history = { "corp:alpha|c1": [
                { id: "a1", sender: "Ada", senderId: "u1", text: "needle one", sentAtMs: now - 5 * 86400000, fromMe: false, attachments: ["p.png"] },
                { id: "a2", sender: "Bob", senderId: "u2", text: "needle two", sentAtMs: now - 1000, fromMe: false, attachments: ["a.pdf"] },
                { id: "a3", sender: "Cy", senderId: "u3", text: "needle three", sentAtMs: now - 2000, fromMe: false }] }
            const ids = f => { App.search("needle", JSON.stringify(f)); return JSON.parse(App.searchJson).hits.map(h => h.messageId).sort() }
            compare(ids({}), ["a1", "a2", "a3"])
            compare(ids({ people: [{ accountId: "corp:alpha", person: "u2" }] }), ["a2"])
            compare(ids({ people: [{ accountId: "corp:beta", person: "u2" }] }), [])
            compare(ids({ hasAttachment: true }), ["a1", "a2"])
            compare(ids({ hasAttachment: true, attachmentKind: "document" }), ["a2"])
            compare(ids({ fromMs: now - 86400000 }), ["a2", "a3"])
            compare(ids({ fromMs: now, toMs: now - 86400000 }), [], "reversed")
            compare(ids({ fromMs: now - 6 * 86400000, toMs: now - 4 * 86400000, people: [{ accountId: "corp:alpha", person: "u1" }], hasAttachment: true }), ["a1"])
        }
    }
}
