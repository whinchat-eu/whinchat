import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The notification settings page: the pause, the switches and the schedule of an area.
Item {
    width: 700; height: 900
    SettingsNotifications { id: page; anchors.fill: parent }

    TestCase {
        name: "Notifications"; when: windowShown
        function init() {
            App.language = "en"; App.init(); wait(50)
            Notifications.pause("off")
            Notifications.prefs = { version: 1, closeToTray: false,
                all: { enabled: true, hideContent: false, schedule: [{ days: [1, 2], start: "22:00", end: "07:00" }] },
                areas: [] }
            wait(50)
        }
        function find(pred, root) {
            root = root || page
            if (pred(root))
                return root
            for (const c of root.children) {
                const r = find(pred, c)
                if (r)
                    return r
            }
            return null
        }
        function all(pred, root, out) {
            out = out || []
            root = root || page
            if (pred(root))
                out.push(root)
            for (const c of root.children)
                all(pred, c, out)
            return out
        }
        function button(text) { return find(o => o instanceof Button && o.text === text) }

        function test_the_mutes_of_this_computer_are_listed_and_can_be_lifted_or_cleared() {
            Comfort.reset()
            verify(!findChild(page, "muteList").visible, "nothing muted: nothing shown")
            Comfort.muteChat("corp:alpha", "c1", "1h")
            Comfort.muteChat("corp:alpha", "c2", "forever")
            wait(50)
            const list = findChild(page, "muteList")
            verify(list.visible)
            compare(all(n => n.objectName === "mute-row").length, 2)
            const name = findChild(page, "mute-lift").Accessible.name
            verify(name.indexOf("Unmute ") === 0 && name.length > 7, "the button names its conversation: " + name)
            findChild(page, "mute-lift").clicked()
            compare(Comfort.mutes.length, 1)
            findChild(page, "mute-clear").clicked()
            compare(Comfort.mutes.length, 0)
            tryVerify(() => !list.visible)
        }
        function test_the_pause_buttons() {
            compare(Notifications.pausedUntilMs, 0)
            mouseClick(button("For 1 hour"))
            verify(Notifications.pausedUntilMs > Date.now() + 59 * 60000)
            wait(50)
            verify(button("Resume notifications").visible)
            mouseClick(button("Resume notifications"))
            compare(Notifications.pausedUntilMs, 0)
        }
        function test_all_and_every_area_have_a_card() {
            const cards = all(o => o.areaName !== undefined && o.areaId !== undefined)
            compare(cards.map(c => c.areaName).join("|"), "All|Work|Private")
            compare(cards[0].areaId, "")
        }
        function test_an_area_follows_all_until_it_is_changed() {
            const cards = all(o => o.areaName !== undefined && o.areaId !== undefined)
            const work = cards[1]
            verify(work.own === null, "no settings of its own yet")
            verify(find(o => o.text === "Follows the settings of All"))
            const sw = all(o => o.label === "Show notifications", work)[0]
            sw.toggledTo(false)
            wait(50)
            verify(work.own !== null && work.own.enabled === false)
            verify(Notifications.prefs.all.enabled, "All is untouched")
            verify(Notifications.prefs.areas[0].schedule.length === 1, "it started as a copy of All")
            mouseClick(all(o => o instanceof Button && o.text === "Follow All again", work)[0])
            wait(50)
            verify(work.own === null)
        }
        function test_the_hide_switch_is_forced_on_by_the_global_privacy_switch() {
            App.notificationHideContent = true
            wait(50)
            const sw = all(o => o.label === "Hide the message text")[0]
            verify(sw.value && !sw.enabled)
            App.notificationHideContent = false
        }
        function test_the_schedule_is_edited_rule_by_rule() {
            const editor = all(o => o.validTime !== undefined && o.areaId === "")[0]
            verify(editor.validTime("7:05") && editor.validTime("23:59") && editor.validTime("00:00"))
            verify(!editor.validTime("24:00") && !editor.validTime("7:5") && !editor.validTime("noon"))
            compare(editor.padded("7:05"), "07:05")
            // A day is switched off and on; the last day of a rule stays.
            const wed = all(o => o.label === "Wed", editor)[0]
            mouseClick(wed)
            compare(JSON.stringify(Notifications.prefs.all.schedule[0].days), "[1,2,3]")
            mouseClick(wed)
            mouseClick(all(o => o.label === "Tue", editor)[0])
            compare(JSON.stringify(Notifications.prefs.all.schedule[0].days), "[1]")
            mouseClick(all(o => o.label === "Mon", editor)[0])
            compare(JSON.stringify(Notifications.prefs.all.schedule[0].days), "[1]", "a rule keeps one day")
            // A new rule and a removed one.
            mouseClick(button("Add times"))
            compare(Notifications.prefs.all.schedule.length, 2)
            compare(Notifications.prefs.all.schedule[1].start, "22:00")
            const remove = all(o => o instanceof Button && o.Accessible.name === "Remove these times", editor)
            compare(remove.length, 2)
            mouseClick(remove[0])
            compare(Notifications.prefs.all.schedule.length, 1)
            mouseClick(all(o => o instanceof Button && o.Accessible.name === "Remove these times", editor)[0])
            compare(Notifications.prefs.all.schedule.length, 0)
            verify(find(o => o.text === "No times set." && o.visible))
        }
        function test_the_time_fields_take_only_valid_times() {
            const editor = all(o => o.validTime !== undefined && o.areaId === "")[0]
            const fields = all(o => o instanceof TextField, editor)
            compare(fields.length, 2)
            fields[0].forceActiveFocus()
            fields[0].text = "6:30"
            fields[0].editingFinished()
            compare(Notifications.prefs.all.schedule[0].start, "06:30")
            fields[1].forceActiveFocus()
            fields[1].text = "later"
            fields[1].editingFinished()
            compare(Notifications.prefs.all.schedule[0].end, "07:00", "an invalid time changes nothing")
        }
        function test_days_have_full_names_for_assistive_technology() {
            const sat = find(o => o.label === "Sat")
            compare(sat.Accessible.name, "Saturday")
            compare(sat.Accessible.role, Accessible.CheckBox)
        }
        function test_the_tray_choice_and_its_note() {
            Notifications.trayAvailable = false
            verify(find(o => o.text && o.text.indexOf("shows no tray icons") >= 0 && o.visible))
            Notifications.trayAvailable = true
            verify(!find(o => o.text && o.text.indexOf("shows no tray icons") >= 0 && o.visible))
            const sw = all(o => o.label === "Closing the window keeps Whinchat in the tray")[0]
            sw.toggledTo(true)
            verify(Notifications.closeToTray)
            sw.toggledTo(false)
        }
        function test_the_demo_list_shows_only_when_there_is_one() {
            Notifications.recordedJson = ""
            verify(!find(o => o.text === "Notifications of this demo" && o.visible))
            Notifications.recordedJson = "[]"
            verify(find(o => o.text === "Notifications of this demo" && o.visible))
            verify(find(o => o.text === "None yet." && o.visible))
            Notifications.recordedJson = JSON.stringify([{ title: "Demo Bravo", body: "New message" }])
            wait(50)
            verify(find(o => o.text === "Demo Bravo" && o.visible))
            Notifications.recordedJson = ""
        }
    }
}
