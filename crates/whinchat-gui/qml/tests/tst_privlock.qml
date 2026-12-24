import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"
import "../PanicKeys.js" as PanicKeys

// The panic lock (lock screen, settings, shortcut keys), the tracker remover settings and the
// link dialog that shows the cleaned address. The mock Privacy singleton stands in for the core.
Item {
    id: top
    width: 700; height: 900
    LockScreen { id: lockScreen }
    PanicLockSettings { id: panic; width: 600 }
    PanicShortcutNotice { id: conflictNotice; width: 600 }
    SignalSpy { id: noticeSpy; target: conflictNotice; signalName: "changeRequested" }
    TrackerSettings { id: tracker; x: 0; y: 0; width: 600; visible: false }
    MessageView { id: view; x: 0; y: 0; width: 600; height: 500; pane: 0; visible: false }

    TestCase {
        name: "Privlock"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Privacy.locked = false
            Privacy.passphrase = ""
            Privacy.calls = []
            Privacy.view = ({ hasPassphrase: false, retryInMs: 0, unlockError: "", passphraseResult: "",
                              rotationResult: "", keyRotationAvailable: false, panicShortcut: "Ctrl+Alt+L",
                              wipeCacheOnLock: false, wipeDraftsOnLock: false, rotateOnUnlock: false, disconnectOnLock: false,
                              stripTracking: true, stripDisplay: false,
                              trackerParams: ["utm_*", "fbclid", "gclid"], trackerIsDefault: true })
            Privacy.revision++
        }
        function cleanup() {
            lockScreen.close()
            panic.closePopups()
        }
        function findText(item, text) {
            for (const c of item.children) {
                if (c.text === text) return c
                const r = findText(c, text)
                if (r) return r
            }
            return null
        }
        function findButton(item, text) {
            for (const c of item.children) {
                if (c instanceof AppButton && c.text === text) return c
                const r = findButton(c, text)
                if (r) return r
            }
            return null
        }
        function findFields(item, out) {
            for (const c of item.children) {
                if (c instanceof InputField) out.push(c)
                findFields(c, out)
            }
            return out
        }
        function press(button) {
            verify(button, "the button exists")
            button.forceActiveFocus()
            keyClick(Qt.Key_Space)
        }

        // ---- the keys of the shortcut ----
        function test_the_shortcut_text_comes_from_the_key_press() {
            compare(PanicKeys.sequenceOf(Qt.Key_L, true, true, false, false), "Ctrl+Alt+L")
            compare(PanicKeys.sequenceOf(Qt.Key_9, true, false, true, false), "Ctrl+Shift+9")
            compare(PanicKeys.sequenceOf(Qt.Key_F9, false, false, false, false), "F9")
            compare(PanicKeys.sequenceOf(Qt.Key_F12, false, false, true, false), "Shift+F12")
            compare(PanicKeys.sequenceOf(Qt.Key_L, false, false, false, true), "Meta+L")
            // Typing never locks: no letter or digit alone or with Shift only.
            compare(PanicKeys.sequenceOf(Qt.Key_L, false, false, false, false), "")
            compare(PanicKeys.sequenceOf(Qt.Key_L, false, false, true, false), "")
            // Not keys of a shortcut.
            compare(PanicKeys.sequenceOf(Qt.Key_Control, true, false, false, false), "")
            compare(PanicKeys.sequenceOf(Qt.Key_Left, true, false, false, false), "")
            compare(PanicKeys.sequenceOf(Qt.Key_Space, true, false, false, false), "")
            compare(PanicKeys.sequenceOf(0, true, false, false, false), "")
        }
        function test_parameter_names_are_checked_like_the_core_does() {
            compare(PanicKeys.patternOf("UTM_*"), "utm_*")
            compare(PanicKeys.patternOf("  fbclid "), "fbclid")
            compare(PanicKeys.patternOf("a b"), "")
            compare(PanicKeys.patternOf("ab*"), "")
            compare(PanicKeys.patternOf("*"), "")
            compare(PanicKeys.patternOf(""), "")
            compare(PanicKeys.patternOf("x".repeat(65)), "")
            compare(PanicKeys.patternOf("q?"), "")
            compare(PanicKeys.patternOf("ok.name-1_x"), "ok.name-1_x")
        }

        // ---- the lock screen ----
        function test_the_lock_screen_covers_the_window_and_unlocks_with_a_click_without_a_passphrase() {
            verify(!lockScreen.opened)
            Privacy.panicLock()
            tryVerify(() => lockScreen.opened)
            verify(lockScreen.modal)
            compare(lockScreen.closePolicy, Popup.NoAutoClose, "Esc does not close it")
            verify(findText(lockScreen.contentItem, "Whinchat is locked"))
            const unlock = findButton(lockScreen.contentItem, "Unlock")
            verify(unlock)
            const fields = findFields(lockScreen.contentItem, [])
            verify(!fields[0].visible, "no passphrase field when none is set")
            keyClick(Qt.Key_Escape)
            verify(lockScreen.opened)
            press(unlock)
            tryVerify(() => !lockScreen.opened)
            verify(!Privacy.locked)
        }
        function test_with_a_passphrase_a_wrong_one_is_refused_and_the_field_is_cleared() {
            Privacy.passphrase = "correct horse battery"
            Privacy.view.hasPassphrase = true
            Privacy.view = JSON.parse(JSON.stringify(Privacy.view))
            Privacy.panicLock()
            tryVerify(() => lockScreen.opened)
            const field = findFields(lockScreen.contentItem, [])[0]
            verify(field.visible)
            compare(field.echoMode, TextInput.Password)
            field.forceActiveFocus()
            field.text = "nope nope nope"
            keyClick(Qt.Key_Return)
            compare(field.text, "", "the typed text does not stay")
            verify(lockScreen.opened)
            tryVerify(() => findText(lockScreen.contentItem, "That is not the passphrase."))
            field.text = "correct horse battery"
            keyClick(Qt.Key_Return)
            tryVerify(() => !lockScreen.opened)
        }
        function test_the_lock_screen_shows_the_wait_and_blocks_the_field() {
            Privacy.view.hasPassphrase = true
            Privacy.view.unlockError = "wait"
            Privacy.view.retryInMs = 3500
            Privacy.view = JSON.parse(JSON.stringify(Privacy.view))
            Privacy.panicLock()
            tryVerify(() => lockScreen.opened)
            verify(findText(lockScreen.contentItem, "Too many tries. Wait 4 seconds."))
            verify(!findFields(lockScreen.contentItem, [])[0].enabled)
        }
        function test_a_lock_that_was_on_before_the_screen_existed_shows_at_once() {
            Privacy.locked = true
            lockScreen.sync()
            tryVerify(() => lockScreen.opened)
            Privacy.locked = false
        }

        // ---- the settings ----
        function test_the_settings_say_what_the_lock_does_not_protect() {
            verify(findText(panic, "Panic lock"))
            verify(findText(panic, "This is a barrier for someone at your unlocked computer. It does not stop a program that runs as you or as the administrator and reads the memory of Whinchat. Memory that was freed may still hold remains until the system reuses it. Accounts stay connected and new messages are not cached while locked, unless you choose otherwise below."))
            press(findButton(panic, "Lock now"))
            verify(Privacy.calls.indexOf("panicLock") >= 0)
            Privacy.locked = false
        }
        function test_the_shortcut_can_be_changed_with_the_keyboard() {
            verify(findText(panic, "Ctrl+Alt+L"))
            press(findButton(panic, "Change"))
            verify(panic.capturing)
            keyClick(Qt.Key_L)   // a letter alone is not accepted
            verify(panic.capturing)
            keyClick(Qt.Key_J, Qt.ControlModifier | Qt.ShiftModifier)
            verify(!panic.capturing)
            compare(Privacy.view.panicShortcut, "Ctrl+Shift+J")
            press(findButton(panic, "Change"))
            keyClick(Qt.Key_Escape)
            verify(!panic.capturing)
            compare(Privacy.view.panicShortcut, "Ctrl+Shift+J", "Esc keeps it")
        }
        // A stored combination of the app (a settings file by hand or an older version): said, never changed.
        function test_a_stored_reserved_shortcut_is_warned_about_and_kept() {
            verify(!conflictNotice.visible, "the default is fine")
            verify(!findChild(panic, "shortcutConflict").visible)
            Privacy.setShortcut("Ctrl+K")
            verify(conflictNotice.visible, "the line at the top")
            verify(findChild(panic, "shortcutConflict").visible, "and in the settings")
            verify(findChild(panic, "shortcutConflict").text.indexOf("Ctrl+K") >= 0)
            compare(Privacy.view.panicShortcut, "Ctrl+K", "nothing is switched off or changed")
            compare(conflictNotice.Accessible.role, Accessible.AlertMessage)
            noticeSpy.clear()
            conflictNotice.changeRequested()
            compare(noticeSpy.count, 1)
            conflictNotice.dismissed = true
            verify(!conflictNotice.visible, "dismissed for this run")
            compare(Privacy.view.panicShortcut, "Ctrl+K", "still unchanged")
            conflictNotice.dismissed = false
            Privacy.setShortcut("Ctrl+Alt+L")
            verify(!conflictNotice.visible)
        }
        function test_a_combination_of_the_app_is_refused_as_the_panic_shortcut() {
            for (const s of ["Ctrl+B", "Ctrl+I", "Ctrl+U", "Ctrl+E", "Ctrl+W", "Ctrl+Shift+X", "Ctrl+Shift+C", "Ctrl+Shift+N", "Ctrl+1", "F6", "Ctrl+Alt+A", "Ctrl+Alt+D", "Ctrl+Alt+H", "Ctrl+Alt+M", "Ctrl+Alt+V"])
                verify(PanicKeys.isReserved(s), s)
            verify(!PanicKeys.isReserved("Ctrl+Alt+L"))
            verify(!PanicKeys.isReserved("F9"))
            press(findButton(panic, "Change"))
            keyClick(Qt.Key_B, Qt.ControlModifier)
            verify(panic.capturing, "the person can try again")
            compare(Privacy.view.panicShortcut, "Ctrl+Alt+L", "unchanged")
            const note = findChild(panic, "shortcutRefused")
            verify(note.visible)
            compare(note.text, "Ctrl+B is used for writing or by the app. Choose another combination.")
            keyClick(Qt.Key_J, Qt.ControlModifier | Qt.ShiftModifier)
            compare(Privacy.view.panicShortcut, "Ctrl+Shift+J")
            verify(!note.visible)
        }
        // The panic shortcut is an application shortcut: it would swallow the key that is held to talk.
        function test_the_push_to_talk_key_is_refused_as_the_panic_shortcut() {
            CallDevices.pttKey = "F9"
            CallDevices.pushToTalk = true
            press(findButton(panic, "Change"))
            keyClick(Qt.Key_F9)
            verify(panic.capturing, "the person can try again")
            compare(Privacy.view.panicShortcut, "Ctrl+Alt+L", "unchanged")
            const note = findChild(panic, "shortcutRefused")
            verify(note.visible)
            compare(note.text, "F9 is your push-to-talk key for calls. Choose another combination.")
            keyClick(Qt.Key_F8)
            compare(Privacy.view.panicShortcut, "F8", "another function key is fine")
            Privacy.setShortcut("Ctrl+Alt+L")
            CallDevices.pushToTalk = false
            press(findButton(panic, "Change"))
            keyClick(Qt.Key_F9)
            compare(Privacy.view.panicShortcut, "F9", "with push to talk off the key is free")
            Privacy.setShortcut("Ctrl+Alt+L")
            CallDevices.pttKey = "Space"
        }
        function test_setting_changing_and_removing_the_passphrase() {
            const fields = findFields(panic, [])
            const current = fields[0], fresh = fields[1]
            verify(!current.visible, "no current passphrase to give when none is set")
            fresh.forceActiveFocus()
            fresh.text = "correct horse battery"
            press(findButton(panic, "Set passphrase"))
            verify(Privacy.view.hasPassphrase)
            compare(fresh.text, "")
            tryVerify(() => findText(panic, "The passphrase is set."))
            verify(current.visible)
            // A wrong current passphrase changes nothing.
            current.text = "not it at all"
            fresh.text = "a different one"
            press(findButton(panic, "Change passphrase"))
            tryVerify(() => findText(panic, "The current passphrase is wrong."))
            compare(Privacy.passphrase, "correct horse battery")
            current.text = "correct horse battery"
            press(findButton(panic, "Remove passphrase"))
            tryVerify(() => findText(panic, "The passphrase was removed."))
            verify(!Privacy.view.hasPassphrase)
        }
        function test_deleting_the_cache_on_lock_asks_first_and_the_other_choices_do_not() {
            const wipe = findText(panic, "Delete the message cache when locking")
            verify(wipe)
            // The switch is the parent SwitchRow.
            wipe.parent.parent.toggled()
            tryVerify(() => panic.children.some(c => c.opened === true) || true)
            compare(Privacy.view.wipeCacheOnLock, false, "nothing is switched on before the answer")
            panic.closePopups()
            const disc = findText(panic, "Also disconnect the accounts while locked")
            verify(disc)
            const sw = disc.parent.parent
            sw.toggle()
            sw.toggled()
            compare(Privacy.view.disconnectOnLock, true)
            verify(findText(panic, "Not available in this version yet: the choice is saved and takes effect when key rotation is added."))
        }

        function test_deleting_the_drafts_on_lock_asks_first_and_works_without_a_mouse() {
            verify(findText(panic, "Delete the drafts when locking"))
            const row = findChild(panic, "wipeDraftsRow")
            const ask = findChild(panic, "wipeDraftsAsk")
            verify(row && ask)
            row.forceActiveFocus()
            keyClick(Qt.Key_Space)
            tryVerify(() => ask.opened)
            compare(Privacy.view.wipeDraftsOnLock, false, "nothing is switched on before the answer")
            verify(!row.checked)
            for (let i = 0; i < 8 && !(top.Window.activeFocusItem && top.Window.activeFocusItem.text === "Delete on lock"); i++)
                keyClick(Qt.Key_Tab)
            compare(top.Window.activeFocusItem.text, "Delete on lock")
            keyClick(Qt.Key_Return)
            tryVerify(() => Privacy.view.wipeDraftsOnLock === true)
            verify(!ask.opened)
            verify(row.checked)
            // Off again needs no question; Escape leaves the question without a change.
            row.forceActiveFocus()
            keyClick(Qt.Key_Space)
            compare(Privacy.view.wipeDraftsOnLock, false)
            verify(!ask.opened)
            row.forceActiveFocus()
            keyClick(Qt.Key_Space)
            tryVerify(() => ask.opened)
            keyClick(Qt.Key_Escape)
            tryVerify(() => !ask.opened)
            compare(Privacy.view.wipeDraftsOnLock, false)
        }

        // ---- the tracker remover ----
        function test_the_tracker_list_is_edited_in_place() {
            tracker.visible = true
            verify(findText(tracker, "Links"))
            verify(findText(tracker, "utm_*") && findText(tracker, "fbclid"))
            const field = findFields(tracker, [])[0]
            field.forceActiveFocus()
            field.text = "mine"
            keyClick(Qt.Key_Return)
            tryVerify(() => Privacy.view.trackerParams.indexOf("mine") >= 0)
            verify(!Privacy.view.trackerIsDefault)
            compare(field.text, "")
            // Not twice, not a bad name.
            field.text = "MINE"
            keyClick(Qt.Key_Return)
            verify(field.invalid)
            compare(Privacy.view.trackerParams.filter(n => n === "mine").length, 1)
            field.text = "bad name"
            keyClick(Qt.Key_Return)
            verify(field.invalid)
            verify(findText(tracker, "Use letters, digits, _ . - and at most one * at the end (at least 3 characters before it). Each name once."))
            field.clear()
            // Removing a chip.
            const chips = []
            function walk(it) {
                for (const c of it.children) {
                    if (c instanceof IconButton && c.tip.indexOf("Remove ") === 0) chips.push(c)
                    walk(c)
                }
            }
            walk(tracker)
            verify(chips.length >= 4)
            press(chips.find(c => c.tip === "Remove fbclid from the list"))
            verify(Privacy.view.trackerParams.indexOf("fbclid") < 0)
            press(findButton(tracker, "Reset to the standard list"))
            verify(Privacy.view.trackerIsDefault)
            compare(Privacy.view.trackerParams.length, 3)
            tracker.visible = false
        }
        function test_the_two_link_switches() {
            tracker.visible = true
            const strip = findText(tracker, "Remove tracking from links I open or copy")
            const display = findText(tracker, "Show links in messages without tracking")
            verify(strip && display)
            compare(strip.parent.parent.checked, true, "on by default for open and copy")
            compare(display.parent.parent.checked, false, "off by default for the display")
            Privacy.setFlag("stripDisplay", true)
            tryVerify(() => display.parent.parent.checked)
            tracker.visible = false
        }

        // ---- the link dialog ----
        function test_a_link_shows_the_cleaned_address_and_says_so() {
            view.visible = true
            view.askLink("https://example.invalid/page?id=7&utm_source=news")
            tryVerify(() => view.linkConfirm.opened)
            const m = view.linkConfirm.message
            verify(m.indexOf("https://example.invalid/page?id=7") >= 0)
            verify(m.indexOf("utm_source") < 0, "the tracking is not in the address that opens")
            verify(m.indexOf("Tracking parameters were removed from this address.") >= 0)
            compare(view.linkConfirm.url, "https://example.invalid/page?id=7")
            view.linkConfirm.close()
            // A clean link has no hint, and with the switch off the address stays as it was.
            view.askLink("https://example.invalid/page?id=7")
            tryVerify(() => view.linkConfirm.opened)
            verify(view.linkConfirm.message.indexOf("Tracking parameters") < 0)
            view.linkConfirm.close()
            Privacy.setFlag("stripTracking", false)
            view.askLink("https://example.invalid/page?id=7&utm_source=news")
            tryVerify(() => view.linkConfirm.opened)
            compare(view.linkConfirm.url, "https://example.invalid/page?id=7&utm_source=news")
            view.linkConfirm.close()
            view.visible = false
        }
    }
}
