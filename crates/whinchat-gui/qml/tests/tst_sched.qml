import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"
import "../SchedText.js" as T

// Scheduled messages: the dialog, the list, the question about missed times and the marker in the
// composer (mock App and Scheduler).
Item {
    width: 800; height: 900
    SendLaterDialog { id: dlg }
    ScheduledList { id: list }
    MissedScheduledDialog { id: missed }
    Composer {
        id: composer
        width: 520
        y: 700
        accountId: "corp:alpha"
        convId: "c1"
    }

    TestCase {
        name: "Sched"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Scheduler.items = []
            Scheduler.calls = []
            Scheduler.addError = ""
            Scheduler.status = "stored"
            Scheduler.resultJson = ""
            Scheduler.gapStart = 0
            Scheduler.touch()
        }
        function cleanup() { dlg.close(); list.close(); missed.close() }
        // The first item below `root` (also in popups) with this object name.
        function find(root, name) {
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return null
                seen.add(it)
                if (it.objectName === name) return it
                for (const c of it.children) { const r = walk(c); if (r) return r }
                if (it.contentItem) return walk(it.contentItem)
                return null
            }
            return walk(root)
        }
        function findAll(root, prefix) {
            const out = []
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                if (String(it.objectName).indexOf(prefix) === 0) out.push(it)
                for (const c of it.children) walk(c)
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return out
        }
        function item(id, extra) {
            return Object.assign({ id: id, account: "corp:alpha", conversation: "c1", title: "Demo Bravo", text: "see you", dueMs: Date.now() + 3600000,
                                   createdMs: Date.now(), files: [], parts: 1 }, extra || {})
        }
        function press(button) { verify(button); button.forceActiveFocus(); keyClick(Qt.Key_Space) }

        function test_the_time_text_is_the_local_time_and_the_tones_are_fixed() {
            compare(T.whenText(new Date(2026, 11, 21, 18, 5).getTime(), "en"), "Mon 2026-12-21 18:05")
            compare(T.whenText(NaN, "en"), "")
            compare(T.tone("missed"), "warn")
            compare(T.tone("uncertain"), "warn")
            compare(T.tone("failed"), "danger")
            compare(T.tone("cannot"), "danger")
            compare(T.tone("waiting"), "ok")
            const f = T.fileNames([{ name: "a" }, { name: "b" }, { name: "c" }, { name: "d" }], 3)
            compare(f.shown.join(), "a,b,c")
            compare(f.more, 1)
            compare(T.forConversation([{ account: "x", conversation: "1" }, { account: "x", conversation: "2" }], "x", "2").length, 1)
        }

        function test_the_dialog_shows_the_presets_and_says_the_app_must_run() {
            dlg.startFor("corp:alpha", "c1", "hello there", "[]", "", true, 8 * 1024 * 1024)
            tryCompare(dlg, "opened", true)
            verify(find(dlg.contentItem, "preset-in-1h"))
            verify(find(dlg.contentItem, "preset-tomorrow"))
            compare(find(dlg.contentItem, "runningNote").text.indexOf("Whinchat must be running at that time"), 0)
            compare(find(dlg.contentItem, "bodyPreview").text, "hello there")
            verify(!find(dlg.contentItem, "storeNote").visible)
        }
        function test_a_preset_shows_the_exact_time_and_scheduling_sends_the_add() {
            dlg.startFor("corp:alpha", "c1", "hello there", '[{"label":"@A","id":"u1"}]', "m1", false, 0)
            tryCompare(dlg, "opened", true)
            press(find(dlg.contentItem, "preset-in-1h"))
            const ms = dlg.timePicker.ms
            verify(ms > Date.now() + 3000000)
            verify(find(dlg.contentItem, "timeResult").text.indexOf(T.whenText(ms, "en")) >= 0)
            verify(dlg.scheduleButton.enabled)
            const done = []
            dlg.scheduled.connect(() => done.push(1))
            press(dlg.scheduleButton)
            compare(Scheduler.calls.length > 0, true)
            const c = Scheduler.calls.find(x => x[0] === "add")
            compare(c[2], "corp:alpha")
            compare(c[3], "c1")
            compare(c[4], "hello there")
            compare(c[6], "m1")
            compare(c[8], ms)
            tryCompare(dlg, "visible", false)
            compare(done.length, 1)
            compare(Scheduler.items.length, 1)
        }
        // A day 30 days ahead (inside the 366 days the store takes), as typed and as a Date.
        function soon() {
            const d = new Date(Date.now() + 30 * 86400000)
            const p = n => String(n).padStart(2, "0")
            return { text: d.getFullYear() + "-" + p(d.getMonth() + 1) + "-" + p(d.getDate()), y: d.getFullYear(), m: d.getMonth(), d: d.getDate() }
        }
        function test_a_typed_time_in_the_past_or_with_a_bad_form_cannot_be_scheduled() {
            dlg.startFor("corp:alpha", "c1", "hello", "[]", "", false, 0)
            tryCompare(dlg, "opened", true)
            const d = dlg.timePicker.dateInput, t = dlg.timePicker.timeInput
            d.text = "2020-01-01"; t.text = "10:00"
            d.textEdited()
            compare(dlg.timePicker.error, "past")
            verify(!dlg.scheduleButton.enabled)
            d.text = "tomorrow"
            d.textEdited()
            compare(dlg.timePicker.error, "date")
            d.text = "2099-05-06"; t.text = "25:00"
            t.textEdited()
            compare(dlg.timePicker.error, "time")
            verify(find(dlg.contentItem, "timeError").visible)
            t.text = "18:30"
            t.textEdited()
            compare(dlg.timePicker.error, "far")
            compare(find(dlg.contentItem, "timeError").text, App.tr("sched-error-time-far", 0))
            verify(!dlg.scheduleButton.enabled)
            const s = soon()
            d.text = s.text
            d.textEdited()
            compare(dlg.timePicker.error, "")
            compare(dlg.timePicker.ms, new Date(s.y, s.m, s.d, 18, 30).getTime())
            verify(dlg.scheduleButton.enabled)
        }
        function test_a_time_that_does_not_exist_is_said_to_move() {
            dlg.startFor("corp:alpha", "c1", "hello", "[]", "", false, 0)
            tryCompare(dlg, "opened", true)
            const s = soon()
            const at = new Date(s.y, s.m, s.d, 2, 0).getTime()
            Scheduler.gapStart = at
            dlg.timePicker.dateInput.text = s.text
            dlg.timePicker.timeInput.text = "02:30"
            dlg.timePicker.timeInput.textEdited()
            verify(dlg.timePicker.shifted)
            verify(find(dlg.contentItem, "timeShifted").visible)
            verify(!find(dlg.contentItem, "timeAmbiguous").visible)
        }
        function test_nothing_can_be_scheduled_without_a_time_or_a_message() {
            dlg.startFor("corp:alpha", "c1", "   ", "[]", "", false, 0)
            tryCompare(dlg, "opened", true)
            press(find(dlg.contentItem, "preset-in-30m"))
            verify(!dlg.scheduleButton.enabled, "no text and no file")
            compare(find(dlg.contentItem, "bodyPreview").text, "(no text, only files)")
        }
        function test_a_refused_add_shows_the_reason_and_keeps_the_dialog() {
            Scheduler.addError = "sched-error-full"
            dlg.startFor("corp:alpha", "c1", "hello", "[]", "", false, 0)
            tryCompare(dlg, "opened", true)
            press(find(dlg.contentItem, "preset-in-30m"))
            press(dlg.scheduleButton)
            tryCompare(dlg, "error", "sched-error-full")
            verify(find(dlg.contentItem, "addError").visible)
            compare(find(dlg.contentItem, "addError").text, "There are already 100 scheduled messages. Delete some first.")
            verify(dlg.visible)
            compare(dlg.token, "")
        }
        function test_without_a_key_store_the_dialog_warns_and_hides_files() {
            Scheduler.status = "memory"
            dlg.startFor("corp:alpha", "c1", "hello", "[]", "", true, 1000000)
            tryCompare(dlg, "opened", true)
            verify(find(dlg.contentItem, "storeNote").visible)
            verify(!find(dlg.contentItem, "addFile").visible)
            Scheduler.status = "stored"
            verify(find(dlg.contentItem, "addFile").visible)
            verify(!find(dlg.contentItem, "storeNote").visible)
        }

        function test_the_list_shows_every_item_with_its_state_and_reason() {
            Scheduler.items = [
                item("a".repeat(32)),
                item("b".repeat(32), { phase: "failed", reason: "denied", title: "Demo Charlie" }),
                item("c".repeat(32), { phase: "cannot", reason: "account", files: [{ name: "plan.pdf", size: 10 }], parts: 2 })]
            Scheduler.touch()
            list.open()
            tryCompare(list, "opened", true)
            const cards = findAll(list.contentItem, "card-")
            compare(cards.length, 3)
            compare(find(cards[0], "phase").text, "Scheduled")
            compare(find(cards[1], "phase").text, "Not sent")
            compare(find(cards[1], "reason").text, "The service does not allow you to write here.")
            compare(find(cards[2], "phase").text, "Cannot be sent")
            verify(find(cards[2], "files").text.indexOf("plan.pdf") >= 0)
            verify(!find(cards[2], "sendNow").visible, "an item that cannot be sent has no send button")
            verify(find(list.contentItem, "runningNote").visible)
            verify(!find(list.contentItem, "emptyNote").visible)
        }
        function test_an_empty_list_says_so() {
            list.open()
            tryCompare(list, "opened", true)
            verify(find(list.contentItem, "emptyNote").visible)
        }
        function test_send_now_and_delete_ask_the_core_and_delete_asks_first() {
            Scheduler.items = [item("a".repeat(32)), item("b".repeat(32))]
            Scheduler.touch()
            list.open()
            tryCompare(list, "opened", true)
            const cards = findAll(list.contentItem, "card-")
            press(find(cards[0], "sendNow"))
            compare(Scheduler.calls.filter(c => c[0] === "sendNow").length, 1)
            tryCompare(Scheduler, "items", Scheduler.items)
            const left = findAll(list.contentItem, "card-")
            compare(left.length, 1)
            press(find(left[0], "delete"))
            tryCompare(list.deleteDialog, "opened", true)
            compare(Scheduler.calls.filter(c => c[0] === "cancel").length, 0, "nothing is deleted before the answer")
            let go = null
            const walk = it => { for (const c of it.children) { if (c instanceof AppButton && c.text === "Delete") go = c; walk(c) } }
            walk(list.deleteDialog.contentItem)
            press(go)
            compare(Scheduler.calls.filter(c => c[0] === "cancel").length, 1)
        }
        function test_the_time_of_an_item_is_changed_in_the_list() {
            Scheduler.items = [item("a".repeat(32))]
            Scheduler.touch()
            list.open()
            tryCompare(list, "opened", true)
            const card = findAll(list.contentItem, "card-")[0]
            press(find(card, "changeTime"))
            const picker = find(card, "timePicker")
            tryCompare(picker, "visible", true)
            press(find(picker, "preset-in-3h"))
            const ms = picker.ms
            press(find(card, "saveTime"))
            const c = Scheduler.calls.find(x => x[0] === "setTime")
            compare(c[2], ms)
        }

        function test_one_dialog_lists_the_missed_items_and_nothing_is_sent_unasked() {
            Scheduler.items = [
                item("a".repeat(32), { dueMs: Date.now() - 7200000 }),
                item("b".repeat(32), { phase: "uncertain", dueMs: Date.now() - 7200000, text: "maybe sent" })]
            Scheduler.touch()
            tryCompare(missed, "opened", true)
            compare(findAll(missed.contentItem, "missed-").length, 2)
            compare(Scheduler.calls.length, 0, "opening asks nothing and sends nothing")
            const cards = findAll(missed.contentItem, "missed-")
            verify(!find(cards[0], "uncertain").visible)
            verify(find(cards[1], "uncertain").visible)
            compare(find(cards[1], "send").text, "Send again")
            compare(find(cards[1], "discard").text, "Do not send")
            press(find(cards[0], "send"))
            compare(Scheduler.calls.filter(c => c[0] === "resolve")[0][2], "send")
            tryCompare(missed, "items", missed.items)
            const later = missed.laterButton
            press(later)
            tryCompare(missed, "visible", false)
            compare(Scheduler.items.length, 1, "decide later leaves the item")
        }
        function test_decide_later_does_not_ask_again_for_the_same_items_but_for_new_ones() {
            Scheduler.items = [item("a".repeat(32), { dueMs: Date.now() - 7200000 })]
            Scheduler.touch()
            tryCompare(missed, "opened", true)
            press(missed.laterButton)
            tryCompare(missed, "visible", false)
            Scheduler.touch()
            wait(50)
            verify(!missed.visible)
            Scheduler.items = Scheduler.items.concat([item("b".repeat(32), { dueMs: Date.now() - 7200000 })])
            Scheduler.touch()
            tryCompare(missed, "opened", true)
        }
        function test_a_missed_item_can_be_rescheduled_or_discarded_from_the_dialog() {
            Scheduler.items = [item("a".repeat(32), { dueMs: Date.now() - 7200000 }), item("b".repeat(32), { dueMs: Date.now() - 7200000 })]
            Scheduler.touch()
            tryCompare(missed, "opened", true)
            const cards = findAll(missed.contentItem, "missed-")
            press(find(cards[0], "in-1h"))
            const r = Scheduler.calls.find(c => c[0] === "resolve")
            compare(r[2], "reschedule")
            verify(r[3] > Date.now() + 3000000)
            press(find(findAll(missed.contentItem, "missed-")[0], "discard"))
            tryCompare(missed, "visible", false)
        }

        function test_the_composer_marks_planned_messages_and_offers_send_later() {
            const asked = []
            composer.sendLaterRequested.connect((t, p, r) => asked.push([t, p, r]))
            verify(!find(composer, "planned").visible)
            Scheduler.items = [item("a".repeat(32), { account: "corp:alpha", conversation: "c1" }),
                               item("b".repeat(32), { account: "corp:alpha", conversation: "c1", dueMs: Date.now() + 7200000 })]
            Scheduler.touch()
            tryCompare(find(composer, "planned"), "visible", true)
            verify(find(composer, "planned").height > 0)
            composer.input.text = "later please"
            press(find(composer, "sendLater"))
            compare(asked.length, 1)
            compare(asked[0][0], "later please")
            composer.scheduledNow()
            compare(composer.input.text, "")
            Scheduler.items = [item("c".repeat(32), { account: "corp:alpha", conversation: "other" })]
            Scheduler.touch()
            tryCompare(find(composer, "planned"), "visible", false)
        }
    }
}
