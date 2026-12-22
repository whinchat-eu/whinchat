import QtQuick
import QtTest
import eu.whinchat.app
import "../"

// Calls in the real Main.qml (with the mocks of the singletons): the rail button opens the call
// list, a ringing call opens the ring, a running call opens its window, the list counts as an
// open dialog, and the lock closes everything. The main window is hidden here as it is in the tray:
// the ring must show anyway. The program itself is run with `--demo` and
// `WHINCHAT_DEMO_CALL=video` (docs/calls.md).
Item {
    width: 400; height: 400
    Main { id: win; visible: false }

    TestCase {
        name: "CallsMain"; when: windowShown

        function find(root, name) {
            const seen = new Set()
            let hit = null
            const walk = it => {
                if (!it || seen.has(it) || hit) return
                seen.add(it)
                if (it.objectName === name) { hit = it; return }
                for (const c of (it.children || [])) walk(c)
                for (const c of (it.data || [])) walk(c)
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return hit
        }
        function init() {
            App.language = "en"; App.init()
            Privacy.locked = false
            Messaging.capsOverride = ({ "corp:alpha": { callAudio: true, callVideo: true, callScreenShare: true, callGroup: false } })
            Calls.actions = []
            Calls.setCalls([])
            Calls.setLog([])
            win.closePopups()
            wait(30)
        }
        function cleanup() {
            Calls.setCalls([])
            Calls.setLog([])
            win.closePopups()
        }
        function test_the_rail_has_a_calls_button_and_it_opens_the_list() {
            const button = find(win, "callsButton")
            verify(button, "the rail has the button")
            tryVerify(() => button.visible, 1000, "an account that can call shows it")
            verify(!win.modalOpen)
            find(win, "callsButton").clicked()
            tryVerify(() => win.modalOpen)
            win.closePopups()
            tryVerify(() => !win.modalOpen)
        }
        function test_a_ringing_call_opens_the_ring_and_a_running_call_its_window() {
            Calls.setCalls([Calls.make({ account: "corp:alpha", call: "r1", conversation: "c1" })])
            tryVerify(() => win.ringWindowItem() !== null, 3000)
            verify(win.ringingCall() !== null)
            Calls.setCalls([Calls.make({ account: "corp:alpha", call: "r1", conversation: "c1", state: "active", security: "transport", connection: "relayed", activeMs: Date.now() - 5000 })])
            tryVerify(() => win.ringWindowItem() === null)
            tryVerify(() => win.callWindowItem() !== null, 3000)
            verify(win.currentCall() !== null)
        }
        function test_the_main_window_shows_the_sharing_strip_while_the_screen_is_shared() {
            const strip = find(win, "sharingStrip")
            verify(strip, "Main.qml has the strip")
            verify(!strip.visible)
            Calls.setCalls([Calls.make({ account: "corp:alpha", call: "s1", conversation: "c1", state: "active", sharingAsking: true, activeMs: Date.now() - 5000 })])
            tryVerify(() => strip.visible)
            compare(find(win, "sharingStripText").text, "Choose what to share in the system dialog. Nothing is shared yet.")
            Calls.setCalls([Calls.make({ account: "corp:alpha", call: "s1", conversation: "c1", state: "active", sharing: true, activeMs: Date.now() - 5000 })])
            tryVerify(() => find(win, "sharingStripText").text === "You are sharing your screen")
            find(win, "sharingStripStop").clicked()
            compare(Calls.actions[Calls.actions.length - 1].name, "setScreenShare")
            compare(Calls.actions[Calls.actions.length - 1].args, ["corp:alpha", "s1", false])
            Calls.setCalls([])
            tryVerify(() => !strip.visible)
        }
        function test_the_lock_takes_the_ring_and_the_list_away() {
            Calls.setLog([{ account: "corp:alpha", call: "x1", conversation: "c1", peer: "Demo Bravo", direction: "incoming", kind: "audio", outcome: "missed", reason: "", startedMs: Date.now(), durationMs: 0, seen: false }])
            win.openCallList()
            tryVerify(() => win.modalOpen)
            Calls.setCalls([Calls.make({ account: "corp:alpha", call: "r2", conversation: "c1" })])
            tryVerify(() => win.ringWindowItem() !== null, 3000)
            Privacy.locked = true
            tryVerify(() => win.ringWindowItem() === null)
            tryVerify(() => !win.modalOpen)
            Privacy.locked = false
        }
        function test_a_chat_window_shows_while_the_main_window_is_hidden() {
            verify(!win.visible)
            App.selectConversation("corp:alpha", "c1")
            win.openInWindow("corp:alpha", "c1")
            tryVerify(() => win.chatWindowAt(0) !== null && win.chatWindowAt(0).visible, 3000)
            verify(win.chatWindowAt(0).transientParent === null)
        }
        function test_a_silent_call_does_not_open_the_ring_but_is_in_the_list() {
            Calls.setCalls([Calls.make({ account: "corp:alpha", call: "s1", conversation: "c1", silent: true })])
            wait(150)
            verify(win.ringWindowItem() === null)
            verify(win.ringingCall() !== null, "the shortcut can still answer it")
        }
    }
}
