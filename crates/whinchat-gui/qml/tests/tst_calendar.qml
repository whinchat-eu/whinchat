import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The calendar view (read only, all accounts) and the settings of the busy blocker.
Item {
    width: 1000; height: 900
    CalendarDialog { id: dlg }
    CalendarSyncCard { id: card; width: 600; model: ({ accountId: "corp:alpha", capCalendar: true }) }

    TestCase {
        name: "Calendar"; when: windowShown
        function init() {
            App.language = "en"
            App.init()
            Calendar.accountOverride = ({})
            Calendar.pairOverride = ({})
            Calendar.pairState = ({})
            Calendar.calls = []
            Calendar.touch()
            dlg.mode = "week"
        }
        function cleanup() { dlg.close(); card.confirmDialog.close() }

        // Every item below `root` (including the content of lists) that has this predicate true.
        function all(root, pred) {
            const out = []
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                if (pred(it)) out.push(it)
                for (const c of it.children) walk(c)
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return out
        }
        function named(root, part) { return all(root, it => String(it.Accessible.name).indexOf(part) >= 0) }
        function texts(root, part) { return all(root, it => it.text !== undefined && String(it.text).indexOf(part) >= 0) }
        function open() {
            dlg.open()
            tryCompare(dlg, "opened", true)
        }
        function switchRow(label) { return all(card, it => it instanceof SwitchRow && it.label.indexOf(label) === 0)[0] }
        // Operates a switch the way a keyboard user does.
        function flip(sw) {
            sw.forceActiveFocus()
            keyClick(Qt.Key_Space)
        }
        function findButton(root, text) { return all(root, it => it instanceof AppButton && it.text === text)[0] }

        function test_the_agenda_merges_the_accounts_and_marks_overlaps() {
            open()
            dlg.setMode("agenda")
            tryCompare(dlg.data.events, "length", 9)
            compare(dlg.overlapCount, 2, "two overlaps between the accounts")
            tryVerify(() => named(dlg.list, "Project review").length > 0)
            const review = named(dlg.list, "Project review")[0]
            verify(review.Accessible.name.indexOf("Overlaps with Demo Beta") > 0, review.Accessible.name)
            tryVerify(() => named(dlg.list, "Busy (details hidden by the service)").length > 0, 2000, "a hidden title is shown as busy")
            // The colours and abbreviations of the account list.
            verify(dlg.data.events.some(e => e.abbr === "DA" && e.color === "#3A6593"))
            verify(dlg.data.events.some(e => e.abbr === "DB" && e.color === "#C2570C"))
            tryVerify(() => texts(dlg.contentItem, "Overlap: Overlaps with").length > 0)
        }
        function test_this_view_never_changes_anything() {
            open()
            dlg.setMode("agenda")
            dlg.refresh()
            dlg.step(1)
            verify(Calendar.calls.length > 0)
            verify(Calendar.calls.every(c => c.indexOf("range") === 0 || c.indexOf("refresh") === 0), Calendar.calls.join())
            verify(texts(dlg.contentItem, "Read only").length > 0, "the note says so")
        }
        // The week that starts today, so that the invented appointments (today and the days after)
        // are in it whatever the weekday.
        function openWeekFromToday() {
            open()
            dlg.anchor = dlg.startOfDay(Date.now())
            tryVerify(() => dlg.grid.shown.length === 9)
        }
        function test_the_week_is_a_time_grid_with_seven_day_columns() {
            open()
            compare(dlg.mode, "week")
            compare(dlg.weekDays.length, 7)
            compare(dlg.spanDays, 7)
            const first = new Date(dlg.anchor)
            compare(first.getHours(), 0)
            compare(first.getDay(), Qt.locale("en").firstDayOfWeek % 7)
            verify(dlg.grid.visible)
            verify(!dlg.list.visible, "the agenda list is only for the agenda")
            compare(dlg.grid.days.length, 7)
            const heads = all(dlg.grid, it => it.Accessible.role === Accessible.Heading)
            compare(heads.length, 7)
        }
        function test_appointments_are_placed_by_their_time() {
            openWeekFromToday()
            const g = dlg.grid
            const placed = name => g.blockOf(g.shown.findIndex(e => e.title === name))
            const review = placed("Project review")
            const dentist = placed("Dentist")
            const lunch = placed("Lunch with Sam")
            verify(review && dentist && lunch)
            // 14:00 and 1.5 hours long: the hour height is the scale
            verify(Math.abs(review.y - (14 * g.hourHeight + 1)) < 1.5, "top " + review.y)
            verify(Math.abs(review.height - (1.5 * g.hourHeight - 2)) < 1.5, "height " + review.height)
            // Project review (14:00-15:30) and Dentist (14:30-16:00) overlap: side by side, same width
            verify(review.x !== dentist.x)
            compare(review.width, dentist.width)
            verify(Math.abs(review.width - (g.columnWidth / 2 - 2)) < 1)
            compare(review.modelData.cols, 2)
            // Lunch (12:00-13:00) overlaps nothing: the whole column
            compare(lunch.modelData.cols, 1)
            verify(Math.abs(lunch.width - (g.columnWidth - 2)) < 1)
            verify(lunch.y < review.y)
        }
        function test_all_day_events_are_in_the_strip_on_top() {
            openWeekFromToday()
            const g = dlg.grid
            compare(g.allDay.lanes, 1)
            compare(g.allDay.bars.length, 1)
            compare(g.barRepeater.count, 1)
            const bar = g.barRepeater.itemAt(0)
            verify(bar.Accessible.name.indexOf("Family trip") > 0, bar.Accessible.name)
            verify(g.blocks.every(b => !g.shown[b.index].allDay), "no all-day block in the hours")
        }
        function test_the_current_time_has_a_line_on_today() {
            openWeekFromToday()
            const g = dlg.grid
            verify(g.mark !== null)
            compare(g.mark.day, 0)
            const now = new Date()
            verify(Math.abs(g.mark.minutes - (now.getHours() * 60 + now.getMinutes())) < 2)
            dlg.anchor = new Date(2100, 0, 4).getTime()
            tryVerify(() => g.mark === null, 2000, "no line in a week without today")
        }
        function test_the_blocks_keep_the_colours_and_names_of_the_accounts() {
            openWeekFromToday()
            const g = dlg.grid
            const review = g.blockOf(g.shown.findIndex(e => e.title === "Project review"))
            compare(review.event.color, "#3A6593")
            compare(review.Accessible.role, Accessible.ListItem)
            verify(review.Accessible.name.indexOf("DA: Project review") === 0, review.Accessible.name)
            verify(review.Accessible.name.indexOf("Overlaps with Demo Beta") > 0, review.Accessible.name)
            for (let i = 0; i < g.blockRepeater.count; ++i)
                verify(g.blockRepeater.itemAt(i).Accessible.name !== "", "a block without a name")
            compare(g.Accessible.role, Accessible.List)
            verify(g.Accessible.name !== "")
        }
        function test_the_keyboard_moves_through_the_grid() {
            openWeekFromToday()
            const g = dlg.grid
            g.forceActiveFocus()
            verify(g.activeFocus)
            g.currentIndex = -1
            keyClick(Qt.Key_Down)
            compare(g.currentIndex, 0)
            keyClick(Qt.Key_Down)
            compare(g.currentIndex, 1)
            keyClick(Qt.Key_Up)
            compare(g.currentIndex, 0)
            keyClick(Qt.Key_End)
            compare(g.currentIndex, g.shown.length - 1)
            keyClick(Qt.Key_Down)
            compare(g.currentIndex, g.shown.length - 1, "stops at the end")
            keyClick(Qt.Key_Home)
            compare(g.currentIndex, 0)
            // the keys of the dialog work from the grid too
            const today = dlg.anchor
            keyClick(Qt.Key_Right)
            compare(dlg.anchor, dlg.addDays(today, 7))
            keyClick(Qt.Key_Left)
            compare(dlg.anchor, today)
            keyClick(Qt.Key_A)
            compare(dlg.mode, "agenda")
            keyClick(Qt.Key_W)
            compare(dlg.mode, "week")
        }
        function test_the_selected_appointment_is_marked_for_assistive_technology() {
            openWeekFromToday()
            const g = dlg.grid
            g.select(1)
            tryVerify(() => {
                const sel = all(g, it => it.Accessible.selected === true)
                return sel.length >= 1 && sel.every(it => it.Accessible.name.indexOf(g.shown[1].title) > 0)
            })
        }

        function test_the_keyboard_changes_the_period_the_view_and_the_appointment() {
            open()
            dlg.setMode("agenda")
            tryCompare(dlg.data.events, "length", 9)
            dlg.list.forceActiveFocus()
            verify(dlg.list.activeFocus)
            dlg.list.currentIndex = 0
            keyClick(Qt.Key_Down)
            compare(dlg.list.currentIndex, 1)
            keyClick(Qt.Key_Up)
            compare(dlg.list.currentIndex, 0)
            const today = dlg.anchor
            keyClick(Qt.Key_Right)
            compare(dlg.anchor, dlg.addDays(today, 30))
            keyClick(Qt.Key_Left)
            compare(dlg.anchor, today)
            keyClick(Qt.Key_Left)
            keyClick(Qt.Key_T)
            compare(dlg.anchor, today)
            keyClick(Qt.Key_W)
            compare(dlg.mode, "week")
            compare(dlg.spanDays, 7)
            verify(dlg.anchor <= Date.now() && dlg.anchor > Date.now() - 7 * 86400000, "the week that holds today")
            keyClick(Qt.Key_A)
            compare(dlg.mode, "agenda")
            Calendar.calls = []
            keyClick(Qt.Key_F5)
            verify(Calendar.calls.indexOf("refresh true") >= 0)
            keyClick(Qt.Key_Escape)
            tryCompare(dlg, "visible", false)
        }
        function test_the_names_for_assistive_technology() {
            open()
            dlg.setMode("agenda")
            tryCompare(dlg.data.events, "length", 9)
            compare(dlg.list.Accessible.role, Accessible.List)
            verify(dlg.list.Accessible.name !== "")
            compare(dlg.list.currentItem.Accessible.role, Accessible.ListItem)
            const row = dlg.list.currentItem.Accessible.name
            verify(row.indexOf("DA") === 0 || row.indexOf("DB") === 0, row)
            for (const b of all(dlg.contentItem, it => it instanceof AbstractButton && it.visible))
                verify(String(b.Accessible.name || b.text) !== "", "a button without a name: " + b)
        }
        function test_a_missing_permission_names_the_scope_and_the_other_accounts_stay() {
            Calendar.accountOverride = ({ "corp:beta": { status: "denied", scope: "Calendars.Read" } })
            Calendar.touch()
            open()
            dlg.setMode("agenda")
            tryCompare(dlg.data.accounts, "length", 2)
            verify(texts(dlg.contentItem, "Calendars.Read").length > 0, "the permission is named")
            verify(dlg.data.events.length > 0 && dlg.data.events.every(e => e.account === "corp:alpha"))
            compare(dlg.overlapCount, 0, "no overlap without the second account")
        }
        function test_other_account_states_say_why() {
            Calendar.accountOverride = ({ "corp:alpha": { status: "off" }, "corp:beta": { status: "error", error: "network" } })
            Calendar.touch()
            open()
            dlg.setMode("agenda")
            tryCompare(dlg.data.accounts, "length", 2)
            verify(texts(dlg.contentItem, "switched off in the privacy settings").length > 0)
            verify(texts(dlg.contentItem, "could not be reached").length > 0)
            verify(texts(dlg.contentItem, "No appointments in this period").length > 0, "the empty state")
            verify(!dlg.list.visible)
        }
        function test_a_period_without_appointments_is_said_so() {
            open()
            dlg.anchor = new Date(2100, 0, 4).getTime()
            tryCompare(dlg.data.events, "length", 0)
            verify(texts(dlg.contentItem, "No appointments in this period").length > 0)
        }
        function test_texts_come_in_german_and_french() {
            for (const [lang, title, today] of [["de", "Kalender", "Heute"], ["fr", "Calendrier", "Aujourd'hui"]]) {
                App.setLanguage(lang)
                wait(30)
                compare(dlg.title, title)
                open()
                verify(findButton(dlg.contentItem, today), lang)
                dlg.close()
            }
            App.setLanguage("en")
        }

        // ---- the settings

        function test_nothing_is_on_until_the_person_switches_it_on() {
            const busy = switchRow("Mirror as")
            verify(busy)
            verify(!busy.value && !busy.checked)
            compare(busy.hint.indexOf("Mirroring creates a \"Busy\" entry"), 0, "the explanation is next to the switch")
            verify(!switchRow("Keep the blocks").visible, "real time needs the mirroring first")
            verify(texts(card, "never title, place, people or notes").length > 0)
            verify(texts(card, "never your own appointments").length > 0)
            compare(Calendar.calls.length, 0)
        }
        function test_the_busy_blocker_is_switched_on_and_off_and_takes_real_time_with_it() {
            flip(switchRow("Mirror as"))
            compare(Calendar.calls[0], "busy corp:alpha corp:beta true")
            tryVerify(() => switchRow("Keep the blocks").visible)
            Calendar.setRealtime("corp:alpha", "corp:beta", true, true)
            tryVerify(() => switchRow("Keep the blocks").value)
            flip(switchRow("Mirror as"))
            tryVerify(() => !switchRow("Keep the blocks").visible)
            compare(Calendar.state("corp:alpha", "corp:beta").realtime, false)
        }
        function test_real_time_asks_first_with_a_warning_and_a_preview() {
            Calendar.setBusyBlock("corp:alpha", "corp:beta", true)
            tryVerify(() => switchRow("Keep the blocks").visible)
            Calendar.calls = []
            flip(switchRow("Keep the blocks"))
            tryCompare(card.confirmDialog, "opened", true)
            verify(Calendar.calls.indexOf("dry corp:alpha corp:beta") >= 0, "the preview is asked for")
            verify(Calendar.calls.every(c => c.indexOf("realtime") < 0), "nothing is switched on yet")
            const msg = card.confirmDialog.message
            verify(msg.indexOf("Automatic mirroring creates, changes and deletes") === 0, msg)
            verify(/Right now this would create \d+ blocks in Demo Beta/.test(msg), msg)
            // No: it stays off.
            findButton(card.confirmDialog.contentItem, "Cancel").clicked()
            verify(!Calendar.state("corp:alpha", "corp:beta").realtime)
            // Yes: it is switched on, with the confirmation.
            flip(switchRow("Keep the blocks"))
            tryCompare(card.confirmDialog, "opened", true)
            findButton(card.confirmDialog.contentItem, "Switch on").clicked()
            verify(Calendar.calls.indexOf("realtime corp:alpha corp:beta true true") >= 0)
            tryVerify(() => switchRow("Keep the blocks").value)
            // Off needs no question.
            flip(switchRow("Keep the blocks"))
            tryVerify(() => !switchRow("Keep the blocks").value)
        }
        function test_the_preview_says_what_would_happen() {
            findButton(card, "Preview").clicked()
            tryVerify(() => texts(card, "Would create").length > 0)
            const t = texts(card, "Would create")[0].text
            verify(/Would create \d+ blocks, change 0 and remove 0\. Nothing was changed\./.test(t), t)
        }
        function test_mirroring_to_an_account_that_cannot_be_written_is_not_offered() {
            Calendar.pairOverride = ({ "corp:alpha|corp:beta": { canWrite: false, writeScope: "Calendars.ReadWrite" } })
            Calendar.touch()
            tryVerify(() => texts(card, "Calendars.ReadWrite").length > 0)
            verify(!switchRow("Mirror as").enabled)
            verify(!findButton(card, "Preview").enabled)
        }
        function test_a_stopped_pair_says_why() {
            Calendar.setBusyBlock("corp:alpha", "corp:beta", true)
            Calendar.setState("corp:alpha", "corp:beta", { status: { state: "stopped", dry: false, create: 0, update: 0, delete: 0,
                unchanged: 0, stop: "marker", failed: 0, atMs: 0 } })
            tryVerify(() => texts(card, "does not keep the mark").length > 0)
        }
        function test_the_shortcuts_are_in_the_list() {
            const help = createTemporaryObject(helpComp, this)
            help.open()
            tryCompare(help, "opened", true)
            verify(named(help.contentItem, "Ctrl+Shift+K").length > 0)
        }
        Component { id: helpComp; ShortcutHelp {} }
    }
}
