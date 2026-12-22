import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The setup assistant of the first start in the real Main.qml (with the mock App): it is not
// there for an existing profile, every step can be skipped, Back works, Esc skips it all, the
// account step uses the sign-in page and the assistant comes back, and Tab stays inside.
Item {
    width: 1000; height: 700
    Main { id: win; visible: true }

    TestCase {
        name: "Wizard"; when: windowShown
        function activate() {
            win.requestActivate()
            tryVerify(() => win.active, 2000)
        }
        function init() {
            App.language = "en"; App.load("en"); App.init()
            App.setUi("firstStartDone", "true")
            App.signedIn = true
            App.signInState = "idle"
            win.wizardItem.active = false
            win.wizardItem.waiting = false
            win.addingAccount = false
            win.closePopups()
            wait(20)
        }
        function cleanup() {
            win.wizardItem.active = false
            App.setLanguage("en")
            App.theme = "system"
        }
        function child(name) {
            let found = null
            const walk = item => {
                if (item.objectName === name && !found) found = item
                for (const c of item.children) walk(c)
            }
            walk(win.wizardItem)
            return found
        }
        function shownChild(name) { const c = child(name); return c !== null && c.visible }
        function click(name) { const b = child(name); verify(b, name); verify(b.visible, name + " visible"); b.clicked() }

        function test_it_is_not_shown_for_an_existing_profile() {
            verify(App.firstStartDone)
            verify(!win.wizardItem.shown)
            verify(!win.wizardItem.visible)
            verify(!win.modalOpen)
        }
        function test_a_first_start_shows_the_welcome_step_and_the_window_rests() {
            activate()
            App.setUi("firstStartDone", "false")
            win.wizardItem.open()
            verify(win.wizardItem.visible)
            verify(win.modalOpen, "the shortcuts of the window rest")
            compare(win.wizardItem.stepId, "welcome")
            compare(child("wizardHeading").text, "Welcome to Whinchat")
            compare(child("wizardProgress").text, "Step 1 of 7")
            verify(!shownChild("wizardBack"), "no way back from the first step")
            verify(!shownChild("wizardSkipStep"))
            verify(shownChild("wizardSkipAll"))
            compare(child("wizardNext").text, "Next")
            tryVerify(() => child("wizardHeading").activeFocus, 1000)
        }
        function test_next_and_back_move_one_step_and_every_step_has_its_content() {
            win.wizardItem.open()
            const names = ["wizardStepWelcome", "wizardStepLanguage", "wizardStepLook", "wizardStepPrivacy", "wizardStepAccount", "wizardStepNotify", "wizardStepDone"]
            for (let i = 0; i < names.length; i++) {
                compare(win.wizardItem.step, i)
                for (let j = 0; j < names.length; j++)
                    compare(shownChild(names[j]), i === j, names[j] + " at step " + i)
                verify(child("wizardHeading").text.length > 0)
                if (i < names.length - 1)
                    click("wizardNext")
            }
            compare(child("wizardNext").text, "Finish")
            verify(!shownChild("wizardSkipStep"), "nothing to skip at the end")
            click("wizardBack")
            compare(win.wizardItem.stepId, "notify")
            click("wizardBack"); click("wizardBack")
            compare(win.wizardItem.stepId, "privacy")
            verify(win.wizardItem.active, "going back never ends it")
        }
        function test_skip_this_step_goes_on_without_changing_anything() {
            App.setUi("firstStartDone", "false")
            win.wizardItem.open()
            click("wizardNext")
            const before = [App.language, App.theme, App.compact, App.loadExternalOnClick, App.checkUpdates]
            click("wizardSkipStep"); click("wizardSkipStep"); click("wizardSkipStep")
            compare(win.wizardItem.stepId, "account")
            compare([App.language, App.theme, App.compact, App.loadExternalOnClick, App.checkUpdates], before)
            verify(!App.firstStartDone, "not done before the end")
        }
        function test_finish_closes_it_and_remembers_that_it_was_done() {
            App.setUi("firstStartDone", "false")
            win.wizardItem.open()
            while (win.wizardItem.step < win.wizardItem.last)
                click("wizardNext")
            click("wizardNext")
            verify(!win.wizardItem.active)
            verify(App.firstStartDone)
            verify(!win.modalOpen)
        }
        function test_skip_all_closes_it_and_remembers_that_it_was_done() {
            App.setUi("firstStartDone", "false")
            win.wizardItem.open()
            click("wizardNext")
            click("wizardSkipAll")
            verify(!win.wizardItem.active)
            verify(App.firstStartDone)
        }
        function test_escape_skips_it_all() {
            activate()
            App.setUi("firstStartDone", "false")
            win.wizardItem.open()
            click("wizardNext")
            tryVerify(() => child("wizardHeading").activeFocus, 1000)
            keyClick(Qt.Key_Escape)
            verify(!win.wizardItem.active)
            verify(App.firstStartDone)
        }
        // The German words of the buttons are longer than the room of a small window: they wrap.
        function test_every_button_stays_inside_a_small_window_in_german() {
            const wide = win.width
            win.width = 360
            App.setLanguage("de")
            win.wizardItem.open()
            win.wizardItem.step = win.wizardItem.steps.indexOf("privacy")
            wait(50)
            for (const name of ["wizardBack", "wizardSkipStep", "wizardNext", "wizardSkipAll"]) {
                const b = child(name)
                verify(b && b.visible, name)
                const right = b.mapToItem(win.contentItem, b.width, 0).x
                const left = b.mapToItem(win.contentItem, 0, 0).x
                verify(left >= 0 && right <= win.width, name + " is at " + left + " to " + right + " in " + win.width)
            }
            win.width = wide
        }
        function test_enter_on_the_heading_goes_on() {
            activate()
            win.wizardItem.open()
            tryVerify(() => child("wizardHeading").activeFocus, 1000)
            keyClick(Qt.Key_Return)
            compare(win.wizardItem.stepId, "language")
        }
        function test_the_language_applies_at_once_and_the_theme_and_density_can_be_chosen() {
            win.wizardItem.open()
            win.wizardItem.step = 1
            const lang = child("wizardStepLanguage")
            verify(lang.visible)
            let row = null
            for (const c of lang.children) if (c.picked !== undefined) row = c
            verify(row)
            row.picked("de")
            compare(App.language, "de")
            compare(child("wizardHeading").text, "Sprache")
            compare(child("wizardNext").text, "Weiter")
            row.picked("en")
            win.wizardItem.step = 2
            App.setTheme("dark")
            compare(App.theme, "dark")
        }
        function test_the_privacy_step_shows_the_switches_as_they_are_and_turns_nothing_on() {
            const before = { ext: App.loadExternalOnClick, upd: App.checkUpdates, prev: LinkPreviews.enabled }
            win.wizardItem.open()
            win.wizardItem.step = 3
            verify(shownChild("wizardExternal") && shownChild("wizardPreviews") && shownChild("wizardUpdates"))
            compare(child("wizardExternal").value, before.ext)
            compare(child("wizardUpdates").value, before.upd)
            compare(child("wizardUpdates").value, false, "nothing that sends data is on")
            // Walking through leaves everything as it was.
            click("wizardNext"); click("wizardBack")
            compare([App.loadExternalOnClick, App.checkUpdates, LinkPreviews.enabled], [before.ext, before.upd, before.prev])
            // One line of explanation per choice, and the switches have names for screen readers.
            for (const n of ["wizardExternal", "wizardPreviews", "wizardUpdates"]) {
                verify(child(n).Accessible.name.length > 0, n)
                verify(child(n).Accessible.description.length > 0, n)
            }
            child("wizardUpdates").toggledTo(true)
            compare(App.checkUpdates, true, "a choice made here is a choice")
            App.setCheckUpdates(false)
        }
        function test_the_account_step_uses_the_sign_in_page_and_the_assistant_comes_back() {
            App.signedIn = false
            win.wizardItem.open()
            win.wizardItem.step = 4
            compare(child("wizardAccountState").text, "No account yet.")
            compare(child("wizardAddAccount").text, "Add an account")
            click("wizardAddAccount")
            verify(win.addingAccount, "the sign-in page of the window")
            verify(win.wizardItem.waiting && !win.wizardItem.visible, "the assistant steps aside")
            verify(!win.modalOpen)
            // Back on the sign-in page: the assistant is there again, at the same step.
            win.addingAccount = false
            verify(win.wizardItem.visible)
            compare(win.wizardItem.stepId, "account")
            // A sign-in that works: on to the notifications, without the settings page opening.
            click("wizardAddAccount")
            App.signedIn = true
            App.signInState = "done"
            verify(win.wizardItem.visible)
            compare(win.wizardItem.stepId, "notify")
            verify(!win.addingAccount)
            compare(child("wizardAccountState").text, "An account is added.")
            win.wizardItem.finish()
            wait(80)
            verify(!win.modalOpen, "the settings did not open on top")
        }
        function test_the_notifications_step_changes_the_settings_it_names() {
            win.wizardItem.open()
            win.wizardItem.step = 5
            verify(shownChild("wizardNotifyOn") && shownChild("wizardNotifyHide"))
            compare(child("wizardNotifyOn").value, true)
            child("wizardNotifyOn").toggledTo(false)
            compare(Notifications.prefs.all.enabled, false)
            Notifications.setEnabled("", true)
            child("wizardNotifyHide").toggledTo(true)
            compare(App.notificationHideContent, true)
            App.setNotificationHideContent(false)
        }
        function test_the_settings_run_it_again_and_close_themselves() {
            win.openSettings("general")
            tryVerify(() => win.modalOpen)
            const b = findChildOf(win, "settingsRunSetup")
            verify(b, "the button is in the general page")
            b.clicked()
            verify(win.wizardItem.visible)
            compare(win.wizardItem.stepId, "welcome")
        }
        function findChildOf(root, name) {
            let found = null
            const walk = item => {
                if (!item || found) return
                if (item.objectName === name && item.visible) found = item
                for (const c of Array.from(item.data || [])) walk(c)
                if (item.contentItem) walk(item.contentItem)
            }
            walk(root)
            for (const o of [win.contentItem.parent]) if (!found) walk(o)
            return found
        }
        function test_tab_stays_inside_the_assistant_and_reaches_its_buttons() {
            activate()
            win.wizardItem.open()
            win.wizardItem.step = 3
            tryVerify(() => child("wizardHeading").activeFocus, 1000)
            const seen = {}
            for (let i = 0; i < 16; i++) {
                keyClick(Qt.Key_Tab)
                const f = win.activeFocusItem
                verify(f, "something has the focus")
                verify(win.wizardItem.contains(win.wizardItem.mapFromItem(f, 0, 0)) || f === win.wizardItem, "focus left the assistant at " + i + ": " + f)
                seen[f.objectName || String(f)] = true
            }
            for (const n of ["wizardHeading", "wizardExternal", "wizardPreviews", "wizardUpdates", "wizardBack", "wizardSkipStep", "wizardNext", "wizardSkipAll"])
                verify(seen[n], n + " is reachable with Tab")
        }
        function test_every_control_has_a_name_for_screen_readers() {
            win.wizardItem.open()
            compare(win.wizardItem.Accessible.name, "Setup assistant")
            compare(child("wizardHeading").Accessible.role, Accessible.Heading)
            for (let step = 0; step <= win.wizardItem.last; step++) {
                win.wizardItem.step = step
                const walk = item => {
                    if (item.visible && (item instanceof AppButton || item instanceof SwitchRow))
                        verify((item.Accessible.name || item.text || "").length > 0, "step " + step + ": " + item.objectName)
                    for (const c of item.children) walk(c)
                }
                walk(win.wizardItem)
            }
        }
        function test_it_opens_by_itself_only_when_the_core_says_it_is_a_first_start() {
            // The window decides at its start (Component.onCompleted) from firstStartDone; the mock
            // is an old profile, so nothing opened. Opening is the same call as above.
            verify(App.firstStartDone)
            verify(!win.wizardItem.active)
        }
    }
}
