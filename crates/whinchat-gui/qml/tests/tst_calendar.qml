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
            Calendar.editAllowed = ({})
            Calendar.editOverride = ({})
            Calendar.editPending = null
            Calendar.editResult = null
            Calendar.userEvents = []
            Calendar.changed = ({})
            Calendar.deleted = ({})
            Calendar.conflictNext = false
            Calendar.touch()
            dlg.mode = "week"
        }
        function cleanup() { dlg.preferredWidth = Theme.px(880); dlg.editor.close(); dlg.confirmDialog.answered = true; dlg.confirmDialog.close(); dlg.close(); card.confirmDialog.close() }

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

        // P12: in a small window the toolbar pushed the content past the right edge of the dialog
        // and squeezed the period to a letter or two.
        function test_a_narrow_dialog_keeps_the_toolbar_and_the_period_inside() {
            dlg.preferredWidth = 440
            open()
            for (const m of ["week", "agenda"]) {
                dlg.mode = m
                wait(50)
                const inner = dlg.contentItem
                const refresh = all(inner, it => it.tip === App.tr("calendar-refresh", 0) && it.visible)[0]
                const right = refresh.mapToItem(inner, refresh.width, 0).x
                verify(right <= inner.width + 1, m + ": " + right + " > " + inner.width)
                const period = all(inner, it => it.visible && it.text === dlg.periodText() && it.Accessible.role === Accessible.Heading)[0]
                verify(period.contentWidth <= period.width + 1, m + ": period cut, " + period.contentWidth + " > " + period.width)
            }
        }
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
            // P12: the French label ("Toute la journée") was cut in the narrow time column.
            App.setLanguage("fr")
            wait(30)
            const label = g.allDayLabel
            compare(label.text, "Toute la journée")
            verify(!label.truncated, "the label is not cut")
            verify(label.y + label.height <= g.allDayStrip.height, "the strip holds the label")
            App.setLanguage("en")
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
        // ---- changing appointments

        function writes() { return Calendar.calls.filter(c => c.indexOf("write") === 0 || c.indexOf("confirm") === 0) }
        function allowAlpha() { Calendar.setEditAllowed("corp:alpha", true); Calendar.calls = [] }
        function titleOf(name) { return dlg.data.events.find(e => e.title === name) }
        function fill(field, text) { field.forceActiveFocus(); field.text = text }

        function test_nothing_can_be_changed_until_the_account_allows_it() {
            openWeekFromToday()
            verify(findButton(dlg.contentItem, "New appointment") === undefined || !findButton(dlg.contentItem, "New appointment").visible)
            compare(dlg.editAccounts.length, 0)
            verify(texts(dlg.contentItem, "Read only").length > 0)
            dlg.grid.select(0)
            for (const k of [Qt.Key_N, Qt.Key_Return, Qt.Key_Delete])
                keyClick(k)
            verify(!dlg.editor.visible && !dlg.confirmDialog.visible)
            compare(Calendar.calls.filter(c => c.indexOf("propose") === 0).length, 0)
            // asked anyway (a bug in the view): the core refuses and says why
            Calendar.proposeEdit("create", "corp:alpha", "", JSON.stringify({ title: "x", location: "", startMs: 1, endMs: 2, allDay: false }))
            tryVerify(() => texts(dlg.contentItem, "switched off for this account").length > 0)
            compare(writes().length, 0)
        }
        function test_the_switch_of_the_account_allows_editing_and_is_off_by_default() {
            const sw = switchRow("Allow changing appointments")
            verify(sw)
            verify(!sw.value)
            verify(sw.hint.indexOf("shown to you first") > 0 && sw.hint.indexOf("Off by default") > 0, sw.hint)
            flip(sw)
            compare(Calendar.calls[0], "allow corp:alpha true")
            tryVerify(() => switchRow("Allow changing appointments").value)
            flip(switchRow("Allow changing appointments"))
            tryVerify(() => !switchRow("Allow changing appointments").value)
            Calendar.editOverride = ({ "corp:alpha": { canWrite: false, scope: "Calendars.ReadWrite" } })
            Calendar.touch()
            tryVerify(() => texts(card, "Calendars.ReadWrite").length > 0)
            verify(!switchRow("Allow changing appointments").enabled, "no permission, no switch")
        }
        function test_a_new_appointment_is_reviewed_and_written_only_after_the_confirmation() {
            allowAlpha()
            openWeekFromToday()
            tryVerify(() => dlg.editAccounts.length === 1)
            const button = findButton(dlg.contentItem, "New appointment")
            verify(button && button.visible)
            button.clicked()
            tryCompare(dlg.editor, "opened", true)
            const ed = dlg.editor
            compare(ed.op, "create")
            compare(ed.account, "corp:alpha")
            // an empty title is not sent
            ed.reviewButton.clicked()
            compare(ed.error, "title")
            verify(ed.visible)
            compare(Calendar.calls.filter(c => c.indexOf("propose") === 0).length, 0)
            fill(ed.titleInput, "Design workshop")
            fill(ed.placeInput, "Room Lighthouse")
            fill(ed.startDateInput, "2026-06-10")
            fill(ed.startTimeInput, "09:00")
            fill(ed.endDateInput, "2026-06-10")
            fill(ed.endTimeInput, "10:30")
            ed.reviewButton.clicked()
            // Reviewing asks for a proposal and writes nothing.
            verify(Calendar.calls.indexOf("propose create corp:alpha") >= 0)
            compare(writes().length, 0)
            tryCompare(dlg.confirmDialog, "opened", true)
            // The question names the account, the title and the time.
            const q = dlg.confirmDialog
            verify(texts(q.contentItem, "Demo Alpha").length > 0)
            verify(texts(q.contentItem, "Design workshop").length > 0)
            verify(texts(q.contentItem, "9:00").length > 0 || texts(q.contentItem, "09:00").length > 0)
            verify(texts(q.contentItem, "Room Lighthouse").length > 0)
            verify(texts(q.contentItem, "Nothing is sent before you press the button").length > 0)
            compare(q.title, "Create this appointment?")
            compare(q.confirmButton.text, "Create")
            compare(writes().length, 0)
            // Cancel: nothing is written.
            q.cancelButton.clicked()
            verify(Calendar.calls.indexOf("cancel") >= 0)
            compare(writes().length, 0)
            compare(Calendar.userEvents.length, 0)
            // Once more, and confirm.
            Calendar.proposeEdit("create", "corp:alpha", "", JSON.stringify({ title: "Design workshop", location: "", startMs: Date.now() + 3600000, endMs: Date.now() + 7200000, allDay: false }))
            tryCompare(dlg.confirmDialog, "opened", true)
            compare(writes().length, 0)
            dlg.confirmDialog.confirmButton.clicked()
            verify(writes().some(c => c.indexOf("confirm tok") === 0))
            verify(Calendar.calls.indexOf("write create") >= 0)
            tryVerify(() => titleOf("Design workshop") !== undefined)
            tryVerify(() => texts(dlg.contentItem, "The appointment was created in Demo Alpha").length > 0)
        }
        function test_escape_on_the_question_drops_the_proposal() {
            allowAlpha()
            openWeekFromToday()
            Calendar.proposeEdit("create", "corp:alpha", "", JSON.stringify({ title: "Maybe", location: "", startMs: Date.now() + 3600000, endMs: Date.now() + 7200000, allDay: false }))
            tryCompare(dlg.confirmDialog, "opened", true)
            keyClick(Qt.Key_Escape)
            tryCompare(dlg.confirmDialog, "visible", false)
            verify(Calendar.calls.indexOf("cancel") >= 0)
            compare(writes().length, 0)
            verify(titleOf("Maybe") === undefined)
        }
        function test_an_appointment_is_changed_with_enter_and_the_question_shows_before_and_after() {
            allowAlpha()
            openWeekFromToday()
            const g = dlg.grid
            g.select(g.shown.findIndex(e => e.title === "Team sync"))
            keyClick(Qt.Key_Return)
            tryCompare(dlg.editor, "opened", true)
            compare(dlg.editor.op, "update")
            compare(dlg.editor.titleInput.text, "Team sync")
            compare(dlg.editor.placeInput.text, "Room Lighthouse")
            compare(dlg.editor.startTimeInput.text, "09:00")
            fill(dlg.editor.titleInput, "Team sync (moved)")
            fill(dlg.editor.startTimeInput, "11:00")
            fill(dlg.editor.endTimeInput, "12:00")
            dlg.editor.reviewButton.clicked()
            tryCompare(dlg.confirmDialog, "opened", true)
            compare(dlg.confirmDialog.title, "Save this change?")
            verify(texts(dlg.confirmDialog.contentItem, "Team sync (moved)").length > 0)
            verify(texts(dlg.confirmDialog.contentItem, "Now: Team sync").length > 0, "what it is now")
            compare(writes().length, 0)
            dlg.confirmDialog.confirmButton.clicked()
            tryVerify(() => titleOf("Team sync (moved)") !== undefined)
            verify(titleOf("Team sync") === undefined)
        }
        function test_the_appointments_of_an_account_that_is_not_allowed_are_not_editable() {
            allowAlpha()
            openWeekFromToday()
            const g = dlg.grid
            g.select(g.shown.findIndex(e => e.title === "Lunch with Sam"))
            keyClick(Qt.Key_Return)
            keyClick(Qt.Key_Delete)
            verify(!dlg.editor.visible && !dlg.confirmDialog.visible)
            compare(Calendar.calls.filter(c => c.indexOf("propose") === 0).length, 0)
        }
        function test_delete_asks_in_red_and_deletes_only_after_the_confirmation() {
            allowAlpha()
            openWeekFromToday()
            const g = dlg.grid
            g.select(g.shown.findIndex(e => e.title === "Planning"))
            keyClick(Qt.Key_Delete)
            tryCompare(dlg.confirmDialog, "opened", true)
            compare(dlg.confirmDialog.title, "Delete this appointment?")
            compare(dlg.confirmDialog.confirmButton.kind, "danger")
            verify(texts(dlg.confirmDialog.contentItem, "Planning").length > 0)
            verify(texts(dlg.confirmDialog.contentItem, "Demo Alpha").length > 0)
            verify(titleOf("Planning") !== undefined, "still there")
            compare(writes().length, 0)
            dlg.confirmDialog.confirmButton.clicked()
            tryVerify(() => titleOf("Planning") === undefined)
            verify(Calendar.calls.indexOf("write delete") >= 0)
        }
        function test_delete_from_the_form() {
            allowAlpha()
            openWeekFromToday()
            const g = dlg.grid
            g.select(g.shown.findIndex(e => e.title === "Customer call"))
            keyClick(Qt.Key_Return)
            tryCompare(dlg.editor, "opened", true)
            findButton(dlg.editor.contentItem, "Delete…").clicked()
            tryCompare(dlg.confirmDialog, "opened", true)
            compare(dlg.confirmDialog.op, "delete")
            compare(writes().length, 0)
        }
        function test_a_conflict_is_reported_and_nothing_is_overwritten() {
            allowAlpha()
            Calendar.conflictNext = true
            openWeekFromToday()
            const g = dlg.grid
            g.select(g.shown.findIndex(e => e.title === "Team sync"))
            keyClick(Qt.Key_Return)
            tryCompare(dlg.editor, "opened", true)
            fill(dlg.editor.titleInput, "Mine")
            dlg.editor.reviewButton.clicked()
            tryCompare(dlg.confirmDialog, "opened", true)
            dlg.confirmDialog.confirmButton.clicked()
            tryVerify(() => texts(dlg.contentItem, "was changed elsewhere in the meantime").length > 0)
            verify(texts(dlg.contentItem, "Nothing was overwritten").length > 0)
            verify(titleOf("Mine") === undefined && titleOf("Team sync") !== undefined)
            verify(Calendar.calls.indexOf("write update") < 0)
            findButton(dlg.contentItem, "Dismiss").clicked()
            tryVerify(() => texts(dlg.contentItem, "was changed elsewhere").length === 0)
        }
        function test_the_form_and_the_question_have_names_for_assistive_technology() {
            allowAlpha()
            openWeekFromToday()
            dlg.newAppointment(Date.now())
            tryCompare(dlg.editor, "opened", true)
            for (const f of [dlg.editor.titleInput, dlg.editor.placeInput, dlg.editor.startDateInput, dlg.editor.startTimeInput,
                             dlg.editor.endDateInput, dlg.editor.endTimeInput])
                verify(String(f.Accessible.name) !== "", "a field without a name: " + f.placeholderText)
            for (const b of all(dlg.editor.contentItem, it => it instanceof AbstractButton && it.visible))
                verify(String(b.Accessible.name || b.text) !== "", "a button without a name")
            dlg.editor.close()
            Calendar.proposeEdit("create", "corp:alpha", "", JSON.stringify({ title: "Named", location: "", startMs: Date.now() + 3600000, endMs: Date.now() + 7200000, allDay: false }))
            tryCompare(dlg.confirmDialog, "opened", true)
            const q = dlg.confirmDialog
            verify(named(q.contentItem, "Account: Demo Alpha").length > 0)
            verify(named(q.contentItem, "Title: Named").length > 0)
            verify(named(q.contentItem, "Time: ").length > 0)
            verify(all(q.contentItem, it => it instanceof AbstractButton && it.visible).every(b => String(b.Accessible.name || b.text) !== ""))
        }
        function test_the_texts_of_editing_come_in_german() {
            allowAlpha()
            App.setLanguage("de")
            wait(30)
            openWeekFromToday()
            dlg.newAppointment(Date.now())
            tryCompare(dlg.editor, "opened", true)
            compare(dlg.editor.title, "Neuer Termin")
            verify(findButton(dlg.editor.contentItem, "Prüfen"))
            App.setLanguage("en")
        }

        function test_the_shortcuts_are_in_the_list() {
            const help = createTemporaryObject(helpComp, this)
            help.open()
            tryCompare(help, "opened", true)
            verify(named(help.contentItem, "Ctrl+Shift+K").length > 0)
        }
        function test_the_list_has_the_message_viewer_and_panic_keys() {
            const help = createTemporaryObject(helpComp, this)
            const heads = help.groups.map(g => g.head)
            verify(heads.indexOf("Messages") >= 0, heads.join())
            verify(heads.indexOf("Pictures and voice messages") >= 0)
            const keys = help.groups.reduce((a, g) => a.concat(g.items.map(i => i.keys)), [])
            verify(keys.indexOf("Ctrl+Up / Ctrl+Down") >= 0)
            verify(keys.indexOf("0 / 1") >= 0)
            verify(keys.indexOf(Privacy.panicShortcut) >= 0, "the panic key as set")
        }
        Component { id: helpComp; ShortcutHelp {} }
    }
}
