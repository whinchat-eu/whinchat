import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"
import "../CallUtil.js" as CallUtil

// Calls (mock Calls, CallDevices, App, Messaging): the ring, the window of a call with its honest
// lock and connection notice, the call list, the call buttons of the header, the settings page
// and the keyboard. The wiring in the real Main.qml is `test_the_main_window_has_the_pieces` here
// and a run of the program with `--demo` (docs/calls.md).
Item {
    id: top
    width: 900; height: 760

    CallRingWindow { id: ring }
    CallList { id: list }
    SettingsCalls { id: settings; width: 700; height: 700 }
    MessageView { id: view; x: 0; width: 700; height: 400; pane: 0 }
    Rail { id: rail; width: 72; height: 600 }
    CallWindows { id: windows }

    TestCase {
        name: "Calls"; when: windowShown

        function findAll(root, name) {
            const out = []
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                if (it.objectName === name) out.push(it)
                for (const c of (it.children || [])) walk(c)
                for (const c of (it.data || [])) walk(c)
                for (const c of (it.contentData || [])) walk(c)
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return out
        }
        function find(root, name) { return findAll(root, name)[0] || null }
        function actions(name) { return Calls.actions.filter(a => a.name === name) }
        function last(name) { const a = actions(name); return a.length ? a[a.length - 1].args : null }
        function caps(extra) {
            Messaging.capsOverride = ({ "corp:alpha": Object.assign({ callAudio: true, callVideo: true, callScreenShare: true, callGroup: false }, extra || {}) })
        }
        function init() {
            App.language = "en"; App.init()
            Theme.scale = 1.0; Theme.compact = false
            Privacy.locked = false
            ring.silenced = ({})
            Messaging.capsOverride = ({})
            Calls.actions = []
            Calls.calls = []
            Calls.log = []
            Calls.notices = []
            Calls.rules = ({ locked: false, callsAllowed: true, videoAllowed: true, screenShareAllowed: true,
                prefs: { ringSound: true, ringVolume: 70, notify: true } })
            Calls.kinds = ({ "corp:alpha|c1": "direct", "corp:alpha|c2": "group" })
            Calls.touch()
            CallDevices.calls = []
            CallDevices.microphoneId = ""
            CallDevices.speakerId = ""
            CallDevices.cameraId = ""
            CallDevices.pushToTalk = false
            CallDevices.pttKey = "Space"
            CallDevices.error = ""
            CallDevices.testStop()
            App.callsHideIp = false
            App.policyJson = JSON.stringify({ present: false, active: false, files: [], warnings: [], locked: ({}), rules: [] })
            App.selectConversation("corp:alpha", "c1")
            wait(30)
        }
        function cleanup() {
            Calls.setCalls([])
            Calls.setLog([])
            list.close()
            for (let i = 0; i < 20 && windows.instances.count > 0; i++) {
                const w = windows.instances.objectAt(0)
                if (!w) break
                w.finished()
            }
            wait(20)
        }
        function ringing(over) { return Calls.make(Object.assign({ account: "corp:alpha", conversation: "c1" }, over || {})) }
        function running(over) {
            return Calls.make(Object.assign({ account: "corp:alpha", conversation: "c1", direction: "outgoing", state: "active", security: "transport",
                connection: "relayed", quality: "good", activeMs: Date.now() - 65000 }, over || {}))
        }
        // Keys go to the window with the focus.
        function activate(w) {
            w.requestActivate()
            tryVerify(() => w.active, 2000)
            w.content.forceActiveFocus()
        }
        function callWindow() {
            for (let i = 0; i < windows.instances.count; i++) {
                const w = windows.instances.objectAt(i)
                if (w) return w
            }
            return null
        }

        // ---- the helpers ----
        function test_time_and_keys() {
            compare(CallUtil.clock(0), "0:00")
            compare(CallUtil.clock(65000), "1:05")
            compare(CallUtil.clock(3725000), "1:02:05")
            compare(CallUtil.clock(-5), "0:00")
            compare(CallUtil.bars("good"), 3)
            compare(CallUtil.bars("unknown"), 0)
            verify(CallUtil.isPtt(0x01000038, 0, 0x01000038, true))
            verify(!CallUtil.isPtt(0x01000038, 0, 0x01000038, false))
            verify(!CallUtil.isPtt(0x01000038, 0, 0, true))
            verify(!CallUtil.isPtt(0x20, 0x04000000, 0x20, true), "Ctrl+Space is a shortcut, not the key")
            verify(CallUtil.isPtt(0x20, 0x02000000, 0x20, true), "Shift does not matter")
            compare(CallUtil.endKey({ outcome: "ended", reason: "privacy", netBlock: "call-net-no-relay" }), "call-net-no-relay")
            compare(CallUtil.endKey({ outcome: "missed", reason: "" }), "call-end-missed")
            compare(CallUtil.endKey({ outcome: "ended", reason: "network" }), "call-end-network")
        }

        // ---- the ring ----
        function test_an_incoming_call_rings_in_a_window_with_name_and_service() {
            caps()
            Calls.setCalls([ringing()])
            tryVerify(() => ring.visible)
            compare(find(ring.content, "ringWho").text, "Demo Bravo")
            compare(find(ring.content, "ringKind").text, "Incoming voice call")
            compare(find(ring.content, "ringAccount").text, "on Demo account")
            verify(!find(ring.content, "acceptAudioButton").visible, "no audio-only button for a voice call")
        }
        // The ring tone is the core's (devices/ring.rs, tests/ringtone.rs): the window plays nothing.
        function test_the_ring_window_asks_the_device_layer_for_nothing() {
            caps()
            Calls.setCalls([ringing()])
            tryVerify(() => ring.visible)
            wait(60)
            compare(CallDevices.calls.filter(a => a.name !== "testStop").length, 0, "a ringing call asks the device layer for nothing")
        }
        function test_a_call_held_back_by_the_rules_has_no_ring_window_but_is_listed() {
            caps()
            Calls.setCalls([ringing({ silent: true })])
            wait(80)
            verify(!ring.visible)
            compare(Calls.heldBack, 1)
            list.show()
            tryVerify(() => list.opened)
            const rows = findAll(list, "liveCall")
            compare(rows.length, 1)
            verify(find(rows[0], "liveAccept").visible, "it can still be answered from the list")
            find(rows[0], "liveAccept").clicked()
            compare(last("accept")[1], "k1")
        }
        function test_a_video_call_can_be_answered_with_sound_only() {
            caps()
            Calls.setCalls([ringing({ kind: "video" })])
            tryVerify(() => ring.visible)
            const audio = find(ring.content, "acceptAudioButton")
            verify(audio.visible)
            audio.clicked()
            compare(last("accept"), ["corp:alpha", "k1", "audio"])
            find(ring.content, "acceptButton").clicked()
            compare(last("accept"), ["corp:alpha", "k1", "video"])
        }
        function test_no_video_button_when_the_account_or_the_policy_has_no_video() {
            caps({ callVideo: false })
            Calls.setCalls([ringing({ kind: "video" })])
            tryVerify(() => ring.visible)
            verify(!find(ring.content, "acceptAudioButton").visible)
            // The one Accept answers with sound only.
            find(ring.content, "acceptButton").clicked()
            compare(last("accept")[2], "audio")
            Calls.setCalls([])
            caps()
            Calls.patchRules({ videoAllowed: false })
            Calls.setCalls([ringing({ kind: "video", call: "k3" })])
            tryVerify(() => ring.visible)
            verify(!find(ring.content, "acceptAudioButton").visible)
        }
        function test_the_ring_counts_the_other_calls_in_the_right_number() {
            caps()
            Calls.setCalls([ringing({ call: "m1" }), ringing({ call: "m2" })])
            tryVerify(() => ring.visible)
            tryVerify(() => find(ring.content, "ringMore").visible)
            compare(find(ring.content, "ringMore").text, "One more call is ringing.")
            Calls.setCalls([ringing({ call: "m1" }), ringing({ call: "m2" }), ringing({ call: "m3" })])
            tryVerify(() => find(ring.content, "ringMore").text === "2 more calls are ringing.")
            App.setLanguage("de")
            tryVerify(() => find(ring.content, "ringMore").text === "Es klingeln noch 2 weitere Anrufe.")
            Calls.setCalls([ringing({ call: "m1" }), ringing({ call: "m2" })])
            tryVerify(() => find(ring.content, "ringMore").text === "Es klingelt noch ein weiterer Anruf.")
            App.setLanguage("en")
        }
        // Every control of the ring and of the call window can be reached with Tab and has a name.
        function test_every_button_of_the_ring_and_the_call_window_has_a_name_and_takes_tab() {
            caps()
            const check = (root, what) => {
                const buttons = findAllOf(root, it => it.checkable !== undefined && it.focusPolicy !== undefined && it.visible)
                verify(buttons.length >= 2, what + ": buttons " + buttons.length)
                for (const b of buttons) {
                    verify((b.focusPolicy & Qt.TabFocus) !== 0, what + ": " + b.objectName + " takes no Tab")
                    verify(String(b.Accessible.name || b.text || "") !== "", what + ": " + b.objectName + " has no name")
                }
            }
            Calls.setCalls([ringing({ kind: "video" })])
            tryVerify(() => ring.visible)
            check(ring.content, "ring")
            Calls.setCalls([running({ kind: "video", videoOn: true })])
            tryVerify(() => callWindow() !== null && callWindow().visible)
            wait(50)
            check(callWindow().content, "call window")
        }
        function findAllOf(root, pred) {
            const out = []
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                if (pred(it)) out.push(it)
                for (const c of (it.children || [])) walk(c)
                for (const c of (it.data || [])) walk(c)
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return out
        }
        function test_decline_enter_and_escape_in_the_ring() {
            caps()
            Calls.setCalls([ringing()])
            tryVerify(() => ring.visible)
            find(ring.content, "declineButton").clicked()
            compare(last("decline"), ["corp:alpha", "k1"])
            // Esc silences the ring window and leaves the call ringing in the list.
            activate(ring)
            keyClick(Qt.Key_Escape)
            tryVerify(() => !ring.visible)
            compare(last("silence"), ["corp:alpha", "k1"])
            verify(Calls.calls.length === 1 && Calls.calls[0].state === "ringing")
            Calls.setCalls([ringing({ call: "k9" })])
            tryVerify(() => ring.visible)
            activate(ring)
            keyClick(Qt.Key_Return)
            compare(last("accept")[1], "k9")
        }
        function test_the_close_button_of_the_ring_silences_it() {
            caps()
            Calls.setCalls([ringing()])
            tryVerify(() => ring.visible)
            ring.close()
            tryVerify(() => !ring.visible)
            compare(last("silence"), ["corp:alpha", "k1"])
            compare(actions("decline").length, 0)
            verify(Calls.calls.length === 1 && Calls.calls[0].state === "ringing")
        }
        function test_nothing_rings_over_the_lock_screen_and_a_neutral_text_has_no_name() {
            caps()
            Calls.setCalls([ringing({ peer: "" })])
            tryVerify(() => ring.visible)
            compare(find(ring.content, "ringWho").text, "Incoming call")
            Privacy.locked = true
            tryVerify(() => !ring.visible)
            Privacy.locked = false
        }

        // ---- the window of a call ----
        function test_a_started_call_opens_its_window_and_shows_the_state() {
            caps()
            Calls.setCalls([running({ state: "calling", security: "none", connection: "unknown", activeMs: 0 })])
            tryVerify(() => callWindow() !== null && callWindow().visible)
            const w = callWindow()
            compare(find(w.content, "callStatus").text, "Calling…")
            Calls.setCalls([running({ state: "reconnecting" })])
            tryCompare(find(w.content, "callStatus"), "text", "Connection lost, reconnecting…")
            Calls.setCalls([running()])
            tryVerify(() => find(w.content, "callStatus").text.indexOf("Connected · 1:") === 0)
        }
        // F8: the camera of a call follows the call window, not the main window.
        function test_the_camera_follows_the_call_window() {
            caps()
            const hiddenNow = () => {
                const a = CallDevices.calls.filter(c => c.name === "setCallWindowHidden")
                return a.length ? a[a.length - 1].args[0] : null
            }
            Calls.setCalls([running({ call: "v1", kind: "video", videoOn: true })])
            tryVerify(() => callWindow() !== null && callWindow().visible)
            const w = callWindow()
            tryCompare(windows, "cameraShown", true)
            compare(hiddenNow(), false)
            w.showMinimized()
            tryVerify(() => hiddenNow() === true, 3000, "minimised: the camera stops")
            w.showNormal()
            tryVerify(() => hiddenNow() === false, 3000, "shown again: the camera comes back")
            w.hide()
            tryVerify(() => hiddenNow() === true, 3000, "hidden: the camera stops")
            w.show()
            tryVerify(() => hiddenNow() === false)
            // The window goes with its call: no call window is on screen.
            Calls.setCalls([])
            Calls.setLog([])
            w.finished()
            tryVerify(() => hiddenNow() === true)
        }
        function test_the_lock_of_a_call_is_honest_about_what_was_negotiated() {
            caps()
            Calls.setCalls([running({ call: "s1", security: "none" })])
            tryVerify(() => callWindow() !== null)
            const w = callWindow()
            const badge = find(w.content, "callSecurity")
            compare(badge.label, "Not protected yet")
            compare(badge.level, "unprotected")
            Calls.setCalls([running({ call: "s1", security: "transport" })])
            tryCompare(badge, "label", "Encrypted to the server, not end-to-end")
            compare(badge.level, "encrypted")
            verify(badge.hint.indexOf("service can listen in") >= 0)
            Calls.setCalls([running({ call: "s1", security: "e2e" })])
            tryCompare(badge, "label", "End-to-end encrypted")
            compare(badge.level, "e2e")
        }
        function test_the_connection_notice_says_what_the_other_side_can_see() {
            caps()
            Calls.setCalls([running({ call: "n1", connection: "direct" })])
            tryVerify(() => callWindow() !== null)
            const note = find(callWindow().content, "callConnection")
            tryVerify(() => note.visible)
            verify(note.Accessible.name.indexOf("can see your IP address") >= 0)
            Calls.setCalls([running({ call: "n1", connection: "relayed" })])
            tryVerify(() => note.Accessible.name.indexOf("does not see your IP address") >= 0)
            Calls.setCalls([running({ call: "n1", connection: "unknown", state: "connecting" })])
            tryVerify(() => !note.visible)
        }
        function test_the_controls_follow_the_capabilities_and_the_policy() {
            caps()
            Calls.setCalls([running({ call: "c1", kind: "video" })])
            tryVerify(() => callWindow() !== null)
            const w = callWindow()
            verify(find(w.content, "cameraButton").visible)
            verify(find(w.content, "shareButton").visible)
            // A voice call has no video track: no camera and no screen to switch on.
            Calls.setCalls([running({ call: "c1", kind: "audio" })])
            tryVerify(() => !find(w.content, "cameraButton").visible)
            verify(!find(w.content, "shareButton").visible)
            Calls.setCalls([running({ call: "c1", kind: "video" })])
            tryVerify(() => find(w.content, "cameraButton").visible)
            caps({ callVideo: false, callScreenShare: false })
            tryVerify(() => !find(w.content, "cameraButton").visible)
            verify(!find(w.content, "shareButton").visible)
            caps()
            Calls.patchRules({ screenShareAllowed: false })
            tryVerify(() => !find(w.content, "shareButton").visible)
            verify(find(w.content, "cameraButton").visible)
            Calls.patchRules({ videoAllowed: false, screenShareAllowed: false })
            tryVerify(() => !find(w.content, "cameraButton").visible)
        }
        function test_mute_camera_share_and_hang_up_send_their_actions() {
            caps()
            Calls.setCalls([running({ call: "a1", kind: "video", videoOn: true })])
            tryVerify(() => callWindow() !== null)
            const w = callWindow()
            find(w.content, "muteButton").clicked()
            compare(last("setMute"), ["corp:alpha", "a1", true])
            find(w.content, "cameraButton").clicked()
            compare(last("setVideo"), ["corp:alpha", "a1", false])
            find(w.content, "shareButton").clicked()
            compare(last("setScreenShare"), ["corp:alpha", "a1", true])
            find(w.content, "hangupButton").clicked()
            compare(last("hangup"), ["corp:alpha", "a1"])
        }
        function test_the_banner_is_there_the_whole_time_the_screen_is_shared_and_stops_it() {
            caps()
            Calls.setCalls([running({ call: "b1", sharing: true })])
            tryVerify(() => callWindow() !== null)
            const w = callWindow()
            const banner = find(w.content, "sharingBanner")
            tryVerify(() => banner.visible)
            compare(banner.Accessible.name, "You are sharing your screen")
            // In the small window too.
            w.mini = true
            verify(banner.visible)
            find(w.content, "sharingStop").clicked()
            compare(last("setScreenShare"), ["corp:alpha", "b1", false])
            Calls.setCalls([running({ call: "b1", sharing: false })])
            tryVerify(() => !banner.visible)
        }
        function test_a_share_that_waits_for_the_dialog_shows_the_notice_and_a_way_out() {
            caps()
            Calls.setCalls([running({ call: "b2", sharingAsking: true })])
            tryVerify(() => callWindow() !== null)
            const w = callWindow()
            const banner = find(w.content, "sharingBanner")
            tryVerify(() => banner.visible)
            compare(find(w.content, "sharingText").text, "Choose what to share in the system dialog. Nothing is shared yet.")
            compare(find(w.content, "sharingStop").text, "Cancel")
            compare(find(w.content, "shareButton").active, true)
            find(w.content, "sharingStop").clicked()
            compare(last("setScreenShare"), ["corp:alpha", "b2", false])
            // Live: the notice says it in plain words and the button stops it.
            Calls.setCalls([running({ call: "b2", sharing: true })])
            tryVerify(() => find(w.content, "sharingText").text === "You are sharing your screen")
            compare(find(w.content, "sharingStop").text, "Stop sharing")
        }
        function test_the_notice_has_no_way_to_be_dismissed_and_follows_the_share_only() {
            caps()
            Calls.setCalls([running({ call: "b3", sharing: true })])
            tryVerify(() => callWindow() !== null)
            const w = callWindow()
            const banner = find(w.content, "sharingBanner")
            tryVerify(() => banner.visible)
            // Escape, the small window and other taps do not take it away.
            keyClick(Qt.Key_Escape)
            w.mini = true
            w.mini = false
            verify(banner.visible)
            // The call's state changes (reconnecting) do not hide it either.
            Calls.setCalls([running({ call: "b3", sharing: true, state: "reconnecting" })])
            wait(30)
            verify(banner.visible)
            verify(find(w.content, "sharingStop").visible)
            // Only the end of the share takes it away.
            Calls.setCalls([running({ call: "b3", sharing: false, state: "reconnecting" })])
            tryVerify(() => !banner.visible)
        }
        function test_a_share_that_did_not_start_says_why_and_shows_no_banner() {
            caps()
            Calls.setCalls([running({ call: "b4", screenNote: "call-screen-refused" })])
            tryVerify(() => callWindow() !== null)
            const w = callWindow()
            const note = find(w.content, "screenNote")
            tryVerify(() => note.visible)
            compare(note.text, "Screen sharing needs a Wayland session with the desktop portal. Nothing was shared.")
            verify(!find(w.content, "sharingBanner").visible)
            Calls.setCalls([running({ call: "b4", screenNote: "call-screen-cancelled" })])
            tryVerify(() => note.text.indexOf("did not start") >= 0)
            Calls.setCalls([running({ call: "b4", sharingAsking: true })])
            tryVerify(() => !note.visible)
        }
        function test_a_group_call_shows_a_tile_per_person_and_switches_to_the_speaker() {
            caps({ callGroup: true })
            Calls.setCalls([running({ call: "g1", group: true, peers: [{ id: "p1", name: "Demo Bravo" }, { id: "p2", name: "Demo Charlie" }, { id: "p3", name: "Demo Delta" }] })])
            tryVerify(() => callWindow() !== null)
            const w = callWindow()
            tryVerify(() => findAll(w.content, "layoutButton").length === 1 && find(w.content, "layoutButton").visible)
            compare(w.peers.length, 3)
            find(w.content, "layoutButton").clicked()
            verify(w.speakerLayout)
            find(w.content, "layoutButton").clicked()
            verify(!w.speakerLayout)
        }
        function test_closing_a_running_call_makes_the_window_small_and_does_not_hang_up() {
            caps()
            Calls.setCalls([running({ call: "m1" })])
            tryVerify(() => callWindow() !== null)
            const w = callWindow()
            w.close()
            verify(w.mini)
            compare(actions("hangup").length, 0)
            // The close is accepted (so the program can quit) and the window comes back.
            tryVerify(() => w.visible, 1000, "the window of a running call comes back")
            verify(find(w.content, "miniBar").visible)
            activate(w)
            keyClick(Qt.Key_Escape)
            tryVerify(() => !w.mini, 1000, "Esc goes back to the big window")
        }
        function test_the_reasons_a_call_ended_are_said_in_words() {
            caps()
            const reasons = { network: "proxy and host rules", policy: "organisation does not allow", privacy: "Hide my IP address", busy: "busy", "failed-ice": "no network path" }
            for (const r of Object.keys(reasons)) {
                const id = "e-" + r
                Calls.setCalls([running({ call: id })])
                tryVerify(() => windows.windowOf("corp:alpha", id) !== null)
                const w = windows.windowOf("corp:alpha", id)
                Calls.setLog([{ account: "corp:alpha", call: id, conversation: "c1", peer: "Demo Bravo", direction: "outgoing", kind: "audio",
                    outcome: "ended", reason: r, startedMs: Date.now(), durationMs: 0, seen: true }])
                Calls.setCalls([])
                tryVerify(() => w.over)
                tryVerify(() => find(w.content, "endedNote").visible)
                verify(find(w.content, "endedNote").children[0].text.indexOf(reasons[r]) >= 0, r)
                verify(!find(w.content, "muteButton").visible)
                find(w.content, "hangupButton").clicked()
                tryVerify(() => windows.windowOf("corp:alpha", id) === null)
            }
        }
        function test_push_to_talk_opens_the_microphone_only_while_the_key_is_held() {
            caps()
            CallDevices.enablePushToTalk(true)
            CallDevices.choosePttKey("F9")
            Calls.setCalls([running({ call: "t1" })])
            tryVerify(() => callWindow() !== null)
            const w = callWindow()
            activate(w)
            CallDevices.calls = []
            keyPress(Qt.Key_F9)
            verify(CallDevices.calls.some(a => a.name === "pttPressed" && a.args[0] === true))
            verify(CallDevices.transmitting)
            keyRelease(Qt.Key_F9)
            verify(CallDevices.calls.some(a => a.name === "pttPressed" && a.args[0] === false))
            verify(!CallDevices.transmitting)
            // Another key does nothing.
            CallDevices.calls = []
            keyClick(Qt.Key_F8)
            compare(CallDevices.calls.filter(a => a.args[0] === true).length, 0)
        }

        // ---- the call list ----
        function entry(over) {
            return Object.assign({ account: "corp:alpha", call: "l1", conversation: "c1", peer: "Demo Bravo", direction: "incoming", kind: "audio",
                outcome: "missed", reason: "", startedMs: Date.now() - 600000, durationMs: 0, seen: false }, over || {})
        }
        function test_missed_calls_are_lit_until_seen_and_the_rail_counts_them() {
            caps()
            Calls.setLog([entry(), entry({ call: "l2", outcome: "ended", reason: "hangup", durationMs: 90000, seen: true })])
            tryVerify(() => find(rail, "callsBadge").visible)
            compare(Calls.missedUnseen, 1)
            list.show()
            tryVerify(() => list.opened)
            tryVerify(() => findAll(list, "callLogRow").length === 2)
            const rows = findAll(list, "callLogRow")
            compare(rows[0].border.width, 2)
            compare(rows[1].border.width, 1)
            find(list, "markAllSeen").clicked()
            compare(last("markSeen"), [""])
            tryCompare(Calls, "missedUnseen", 0)
        }
        // The dialog of a small window is as wide as the screen, not as the longest button.
        function test_the_list_fits_a_small_window_in_german_and_french() {
            caps()
            Calls.setLog([entry({ kind: "video" })])
            list.filter = ""
            const wide = list.preferredWidth
            list.preferredWidth = 330
            for (const lang of ["de", "fr"]) {
                App.setLanguage(lang)
                list.show()
                tryVerify(() => list.opened)
                tryVerify(() => findAll(list, "callLogRow").length === 1, 3000)
                tryVerify(() => find(list, "callBackVideo") !== null)
                wait(50)
                for (const name of ["markAllSeen", "callBack", "callBackVideo"]) {
                    const b = find(list, name)
                    const right = b.mapToItem(list.contentItem, b.width, 0).x
                    verify(right <= list.contentItem.width + 1, lang + " " + name + " ends at " + right + " of " + list.contentItem.width)
                }
                list.close()
                tryVerify(() => !list.opened)
            }
            App.setLanguage("en")
            list.preferredWidth = wide
        }
        function test_call_back_needs_a_conversation_and_the_capability() {
            caps()
            Calls.setLog([entry({ kind: "video" })])
            list.show()
            tryVerify(() => list.opened)
            find(list, "callBack").clicked()
            compare(last("start"), ["corp:alpha", "c1", "audio"])
            find(list, "callBackVideo").clicked()
            compare(last("start"), ["corp:alpha", "c1", "video"])
            caps({ callVideo: false })
            tryVerify(() => !find(list, "callBackVideo").visible)
            Calls.patchRules({ callsAllowed: false })
            tryVerify(() => !find(list, "callBack").visible)
            Calls.patchRules({ callsAllowed: true })
            // Under the lock screen the entries have no name and no conversation: nothing to call.
            Calls.setLog([entry({ peer: "", conversation: "" })])
            tryVerify(() => !find(list, "callBack").visible)
        }
        function test_the_list_can_be_limited_to_one_account() {
            caps()
            Calls.setLog([entry(), entry({ account: "corp:beta", call: "l7", peer: "Demo Echo" })])
            list.show()
            tryVerify(() => list.opened)
            tryVerify(() => findAll(list, "callLogRow").length === 2)
            list.filter = "corp:beta"
            tryVerify(() => list.entries.length === 1 && list.entries[0].call === "l7")
            tryVerify(() => findAll(list, "callLogRow").length === 1)
        }
        function test_an_empty_list_says_so() {
            list.show()
            tryVerify(() => list.opened)
            verify(find(list, "callListEmpty").visible)
        }

        function test_a_hint_about_a_call_this_program_cannot_join_has_no_buttons() {
            Calls.notices = [{ account: "corp:alpha", conversation: "c1", kind: "audio", peer: "Demo Bravo", what: "ringing", atMs: Date.now() }]
            Calls.touch()
            list.show()
            tryVerify(() => list.opened)
            const hint = find(list, "callNotice")
            verify(hint && hint.visible)
            verify(hint.message.indexOf("Demo Bravo is calling") >= 0)
            verify(hint.message.indexOf("service's own app") >= 0)
            verify(!find(list, "callListEmpty").visible)
            verify(find(list, "liveAccept") === null && find(list, "liveDecline") === null, "nothing to answer")
            verify(find(list, "callBack") === null || !find(list, "callBack").visible)
            Calls.notices = []
        }
        function test_the_network_rule_that_stopped_a_call_is_the_reason_shown() {
            Calls.setLog([entry({ outcome: "ended", reason: "privacy", netBlock: "call-net-no-relay" })])
            list.show()
            tryVerify(() => list.opened)
            tryVerify(() => list.log.length === 1)
            verify(list.reasonText(list.log[0]).indexOf("offers no relay") >= 0, list.reasonText(list.log[0]))
        }

        // ---- the header ----
        function test_the_header_offers_calls_only_where_the_account_and_the_conversation_fit() {
            App.selectConversation("corp:alpha", "c1")
            wait(30)
            verify(!find(view, "callAudioButton").visible, "no capability: no button")
            caps()
            tryVerify(() => find(view, "callAudioButton").visible)
            verify(find(view, "callVideoButton").visible)
            mouseClick(find(view, "callVideoButton"))
            compare(last("start"), ["corp:alpha", "c1", "video"])
            caps({ callVideo: false })
            tryVerify(() => !find(view, "callVideoButton").visible)
            verify(find(view, "callAudioButton").visible)
            // A group needs the group capability.
            App.selectConversation("corp:alpha", "c2")
            wait(30)
            caps({ callGroup: false })
            tryVerify(() => !find(view, "callAudioButton").visible)
            caps({ callGroup: true })
            tryVerify(() => find(view, "callAudioButton").visible)
            Calls.patchRules({ callsAllowed: false })
            tryVerify(() => !find(view, "callAudioButton").visible)
        }

        // A small pane has no room for all the buttons: the title would shrink to dots.
        function test_a_small_pane_moves_the_rarer_header_buttons_into_a_menu() {
            App.selectConversation("corp:alpha", "c1")
            wait(30)
            const wide = view.width
            tryVerify(() => find(view, "galleryButton").visible)
            verify(!find(view, "headerMore").visible, "a wide pane has all the buttons")
            view.width = 400
            tryVerify(() => find(view, "headerMore").visible)
            verify(!find(view, "galleryButton").visible)
            compare(find(view, "headerMore").Accessible.name, "More actions")
            const menu = find(view, "headerMoreMenu")
            const shown = () => {
                menu.popup()
                tryVerify(() => menu.opened)
                const texts = []
                for (let i = 0; i < menu.count; i++)
                    if (menu.itemAt(i).visible)
                        texts.push(menu.itemAt(i).text)
                menu.close()
                tryVerify(() => !menu.visible)
                return texts
            }
            compare(shown(), ["Reply later", "Files and pictures of this conversation", "Bookmark this conversation", "Open in new window"])
            // With calls the video call goes into the menu too; the voice call stays a button.
            caps()
            tryVerify(() => find(view, "callAudioButton").visible)
            verify(!find(view, "callVideoButton").visible, "the title keeps room in a small pane")
            compare(shown()[4], "Start a video call")
            menu.itemAt(menu.count - 1).triggered()
            compare(last("start"), ["corp:alpha", "c1", "video"])
            view.width = wide
            tryVerify(() => find(view, "callVideoButton").visible)
            tryVerify(() => find(view, "galleryButton").visible)
            verify(!find(view, "headerMore").visible)
        }
        function test_the_words_of_the_level_show_only_where_the_title_keeps_its_room() {
            App.selectConversation("corp:alpha", "c1")
            wait(30)
            const wide = view.width
            const badge = find(view, "headerSecurity")
            view.width = 900
            tryVerify(() => badge.showLabel)
            App.setLanguage("de")
            view.width = 600
            tryVerify(() => !badge.showLabel, 1000, "the long German words would squeeze the title")
            view.width = 900
            tryVerify(() => badge.showLabel)
            App.setLanguage("en")
            view.width = wide
        }

        // ---- the settings page ----
        function test_hide_my_ip_is_a_switch_with_an_explanation_and_a_note_when_it_is_off() {
            const sw = find(settings, "hideIpSwitch")
            verify(sw.visible)
            verify(sw.hint.indexOf("relay server") >= 0)
            verify(find(settings, "hideIpWarning").visible)
            sw.toggledTo(true)
            verify(App.callsHideIp, "the setting of the app, not a setting of this page")
            tryVerify(() => !find(settings, "hideIpWarning").visible)
            compare(actions("setPref").length, 0)
        }
        function test_hide_my_ip_forced_by_the_organisation_cannot_be_changed_and_says_so() {
            App.callsHideIp = true
            App.policyJson = JSON.stringify({ present: true, active: true, files: [], warnings: [], rules: [],
                locked: { calls_hide_ip: { value: true, source: "policy.toml" } } })
            const sw = find(settings, "hideIpSwitch")
            tryVerify(() => !sw.enabled)
            verify(find(settings, "callsPolicyNote") !== null)
            tryVerify(() => find(settings, "callsPolicyNote").visible)
            verify(find(settings, "callsPolicyNote").text.indexOf("policy.toml") >= 0)
        }
        function test_forbidden_calls_hide_the_controls_and_say_why() {
            Calls.patchRules({ callsAllowed: false, videoAllowed: false })
            tryVerify(() => find(settings, "callsForbidden").visible)
            for (const n of ["devicesSection", "echoSwitch", "gainSwitch", "pttSection", "hideIpSwitch", "ringSection"])
                verify(!find(settings, n).visible, n)
        }
        function test_forbidden_video_hides_the_camera_but_not_the_microphone() {
            Calls.patchRules({ videoAllowed: false, screenShareAllowed: false })
            tryVerify(() => !find(settings, "cameraSection").visible)
            verify(find(settings, "microphoneChoice").visible)
        }
        function test_the_level_meter_and_the_preview_run_only_on_request_and_stop_with_the_page() {
            verify(!CallDevices.microphoneOpen && !CallDevices.cameraOpen)
            find(settings, "levelButton").clicked()
            verify(CallDevices.microphoneOpen && !CallDevices.cameraOpen)
            find(settings, "previewButton").clicked()
            verify(CallDevices.microphoneOpen && CallDevices.cameraOpen)
            find(settings, "levelButton").clicked()
            verify(!CallDevices.microphoneOpen && CallDevices.cameraOpen, "stopping one test leaves the other")
            find(settings, "levelButton").clicked()
            settings.visible = false
            verify(!CallDevices.microphoneOpen && !CallDevices.cameraOpen, "leaving the page closes both")
            settings.visible = true
        }
        function test_a_device_that_went_away_is_named_by_its_kind() {
            verify(!find(settings, "deviceLost-microphone").visible)
            CallDevices.microphoneId = "gone"
            tryVerify(() => find(settings, "deviceLost-microphone").visible)
            verify(find(settings, "deviceLost-microphone").text.indexOf("Microphone") >= 0)
            CallDevices.microphoneId = ""
            tryVerify(() => !find(settings, "deviceLost-microphone").visible)
        }
        function test_a_device_error_is_shown_in_words() {
            CallDevices.error = "calldev-error-failed"
            tryVerify(() => find(settings, "deviceError").visible)
            verify(find(settings, "deviceError").text.indexOf("did not start") >= 0)
        }
        function test_the_processing_switches_belong_to_the_device_layer() {
            find(settings, "echoSwitch").toggledTo(false)
            find(settings, "noiseSwitch").toggledTo(false)
            find(settings, "gainSwitch").toggledTo(true)
            verify(!CallDevices.echoCancel && !CallDevices.noiseSuppress && CallDevices.autoGain)
            compare(actions("setPref").length, 0)
        }
        function test_the_microphone_is_chosen_from_the_list() {
            const row = find(settings, "microphoneChoice")
            verify(row)
            compare(row.choices.length, 2, "system default and the one device")
            row.picked("mock-mic-1")
            compare(CallDevices.calls.filter(a => a.name === "setMicrophone")[0].args, ["mock-mic-1"])
            compare(CallDevices.microphoneId, "mock-mic-1")
        }
        // Named to run before the tests that activate the other windows (a hidden window keeps the
        // focus in the offscreen platform and takes the keys).
        function test_a_push_to_talk_key_capture_refuses_reserved_keys_and_keeps_a_good_one() {
            top.Window.window.requestActivate()
            tryVerify(() => top.Window.window.active, 2000)
            CallDevices.enablePushToTalk(true)
            tryVerify(() => find(settings, "pttChange").visible)
            find(settings, "pttChange").clicked()
            verify(settings.capturing)
            // A chord is a shortcut, not a key to talk with.
            keyClick(Qt.Key_M, Qt.ControlModifier | Qt.AltModifier)
            tryVerify(() => find(settings, "pttUnsupported").visible, 1000)
            verify(settings.capturing, "a refused key keeps the capture open")
            // A key the app uses.
            keyClick(Qt.Key_F5)
            tryVerify(() => find(settings, "pttRefused").visible, 1000)
            verify(!find(settings, "pttUnsupported").visible)
            verify(settings.capturing)
            keyClick(Qt.Key_F9)
            tryVerify(() => !settings.capturing)
            compare(CallDevices.pttKey, "F9")
            verify(!find(settings, "pttRefused").visible)
            // Esc leaves the capture and changes nothing.
            CallDevices.calls = []
            find(settings, "pttChange").clicked()
            keyClick(Qt.Key_Escape)
            verify(!settings.capturing)
            compare(CallDevices.calls.filter(a => a.name === "choosePttKey").length, 0)
        }
        function test_the_ring_sound_can_be_switched_off_and_its_volume_set() {
            Calls.patchPrefs({ ringSound: true, ringVolume: 70 })
            const sw = find(settings, "ringSoundSwitch")
            const vol = find(settings, "ringVolumeSlider")
            verify(sw.visible && sw.checked)
            verify(vol.visible)
            compare(vol.value, 70)
            verify(find(settings, "notifySwitch").visible)
            vol.value = 35
            vol.committed(35)
            compare(last("setPref"), ["ringVolume", "35"])
            sw.toggledTo(false)
            compare(last("setPref"), ["ringSound", "false"])
            tryVerify(() => !vol.visible)
            verify(!sw.checked)
            Calls.patchPrefs({ ringSound: true, ringVolume: 70 })
        }

        // ---- the main window ----
        function test_the_main_window_has_the_pieces() {
            const src = Qt.createComponent("../Main.qml")
            compare(src.status, Component.Ready, src.errorString())
        }
    }
}
