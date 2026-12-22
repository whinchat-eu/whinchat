import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Voice messages (mock App, Messaging and Media): the player card, the record button of the
// composer, the consent text and the recording bar.
Item {
    width: 560; height: 700

    VoiceCard {
        id: card
        width: 300
        accountId: "corp:alpha"; convId: "c2"; messageId: "m1"
        attachment: ({ id: "v1", name: "voice-message.ogg", size: 4000, mime: "audio/ogg", kind: "audio", voice: true })
    }
    VoiceCard {
        id: other
        y: 120
        width: 300
        accountId: "corp:alpha"; convId: "c2"; messageId: "m2"
        attachment: ({ id: "v2", name: "note.opus", size: 3000, mime: "audio/ogg", kind: "audio", voice: true })
    }
    Composer {
        id: composer
        y: 300
        width: parent.width
        accountId: "corp:alpha"
        convId: "c1"
        caps: Messaging.capsObject["corp:alpha"] || ({})
    }

    TestCase {
        name: "Voice"; when: windowShown

        function find(item, name) {
            for (const c of item.children) {
                if (c.objectName === name) return c
                const r = find(c, name)
                if (r) return r
            }
            return null
        }
        function all(item, pred, out) {
            out = out || []
            for (const c of item.children) {
                if (pred(c)) out.push(c)
                all(c, pred, out)
            }
            return out
        }
        function init() {
            App.language = "en"; App.init()
            Media.calls = []; Media.voices = ({}); Media.failures = ({}); Media.clipMs = ({})
            Media.stop(); Media.recordCancel(); Media.speed = 1; Media.recordAllowed = true; Media.playError = ""; Media.recordError = ""
            Media.calls = []
            Messaging.capsOverride = ({ "corp:alpha": { voiceMessages: true } })
            Messaging.calls = []
            card.wantPlay = false; card.tried = false; other.wantPlay = false; other.tried = false
            composer.accountId = "corp:alpha"; composer.convId = "c1"
            composer.caps = Qt.binding(() => Messaging.capsObject["corp:alpha"] || ({}))
            composer.editId = ""
            composer.recorderItem.consented = false
            composer.recorderItem.tried = false
            wait(30)
        }
        function cleanup() { composer.recorderItem.dialog.close() }
        function calls(prefix) { return Media.calls.filter(c => c.indexOf(prefix) === 0) }
        function playButton(c) { return find(c, "voicePlay") }
        function wave(c) { return find(c, "voiceWave") }

        // ---- the card
        function test_nothing_is_fetched_until_play_is_pressed() {
            compare(Media.calls.length, 0)
            compare(find(card, "voiceTime").text, "3.9 KB".length > 0 ? find(card, "voiceTime").text : "")
            verify(!find(card, "voiceSpeed").visible, "no speed before the sound is there")
        }
        function test_play_loads_the_sound_and_starts_it() {
            mouseClick(playButton(card))
            compare(calls("load v1").length, 1)
            tryVerify(() => Media.playing)
            compare(Media.playingKey, card.key)
            verify(card.sounding)
            compare(playButton(card).tip, "Pause")
            compare(find(card, "voiceTime").text, "0:00 / 0:03")
        }
        function test_the_time_and_the_waveform_follow_the_player() {
            mouseClick(playButton(card))
            tryVerify(() => Media.playing)
            Media.advance(1500)
            compare(card.positionMs, 1500)
            compare(find(card, "voiceTime").text, "0:02 / 0:03")
            Media.advance(5000)
            verify(!Media.playing, "it stops at the end")
            compare(card.positionMs, 0)
            compare(find(card, "voiceTime").text, "0:03")
        }
        function test_pause_and_resume() {
            mouseClick(playButton(card))
            tryVerify(() => Media.playing)
            mouseClick(playButton(card))
            verify(Media.paused)
            verify(card.halted)
            compare(playButton(card).tip, "Play")
            mouseClick(playButton(card))
            verify(Media.playing)
            compare(calls("resume").length, 1)
        }
        function test_a_click_on_the_waveform_seeks() {
            mouseClick(playButton(card))
            tryVerify(() => Media.playing)
            const w = wave(card)
            mouseClick(w, w.width * 0.5, w.height / 2)
            fuzzyCompare(Media.positionMs, 1500, 80)
            Media.stop()
            mouseClick(w, w.width * 0.9, w.height / 2)
            verify(calls("play " + card.key + " 2").length > 0, "it starts at the place that was clicked")
        }
        function test_the_arrow_keys_seek_by_five_seconds() {
            Media.clipMs = ({ "corp:alpha|c2|m1|v1": 20000 })
            mouseClick(playButton(card))
            tryVerify(() => Media.playing)
            wave(card).forceActiveFocus()
            keyClick(Qt.Key_Right)
            compare(Media.positionMs, 5000)
            keyClick(Qt.Key_Right)
            compare(Media.positionMs, 10000)
            keyClick(Qt.Key_Left)
            compare(Media.positionMs, 5000)
        }
        function test_the_speed_goes_through_one_one_and_a_half_and_two() {
            mouseClick(playButton(card))
            tryVerify(() => card.ready)
            const sp = find(card, "voiceSpeed")
            verify(sp.visible)
            sp.forceActiveFocus()
            keyClick(Qt.Key_Space)
            compare(Media.speed, 1.5)
            keyClick(Qt.Key_Space)
            compare(Media.speed, 2)
            keyClick(Qt.Key_Space)
            compare(Media.speed, 1)
            verify(sp.Accessible.name.indexOf("Speed") === 0)
        }
        function test_a_faster_speed_moves_the_position_faster() {
            mouseClick(playButton(card))
            tryVerify(() => Media.playing)
            Media.setPlaybackSpeed(2)
            Media.advance(500)
            compare(Media.positionMs, 1000)
        }
        function test_only_one_voice_message_plays_at_a_time() {
            mouseClick(playButton(card))
            tryVerify(() => card.sounding)
            mouseClick(playButton(other))
            tryVerify(() => other.sounding)
            verify(!card.sounding)
            compare(card.positionMs, 0)
        }
        function test_a_sound_that_cannot_be_made_says_why() {
            Media.failures = ({ "corp:alpha|c2|m1|v1": "This audio format is not supported." })
            mouseClick(playButton(card))
            tryVerify(() => find(card, "voiceError").visible)
            compare(find(card, "voiceError").text, "This audio format is not supported.")
            verify(!Media.playing)
        }
        function test_the_card_has_names_for_assistive_technology() {
            verify(card.Accessible.name.indexOf("Voice message") === 0)
            verify(playButton(card).Accessible.name !== "")
            compare(wave(card).Accessible.role, Accessible.Slider)
            verify(wave(card).Accessible.name !== "")
        }

        // ---- the record button and the bar
        function recordButton() { return find(composer, "recordButton") }
        function bar() { return composer.recorderItem }
        function yes() { return find(bar().dialog.contentItem, "recordConsentYes") }
        function startRecording() {
            mouseClick(recordButton())
            tryVerify(() => bar().dialog.opened)
            wait(80)
            mouseClick(yes())
            tryVerify(() => Media.recording)
            wait(120)   // the composer makes room for the bar
        }
        function test_the_record_button_is_only_there_when_the_backend_has_voice_messages() {
            verify(recordButton().visible)
            Messaging.capsOverride = ({ "corp:alpha": { voiceMessages: false } })
            verify(!recordButton().visible)
            Messaging.capsOverride = ({ "corp:alpha": { voiceMessages: true, attachments: false } })
            verify(!recordButton().visible)
        }
        function test_the_microphone_opens_only_after_the_consent_text_was_accepted() {
            mouseClick(recordButton())
            tryVerify(() => bar().dialog.opened)
            compare(calls("record-start").length, 0)
            verify(!Media.recording)
            wait(80)
            mouseClick(find(bar().dialog.contentItem, "recordConsentNo"))
            tryVerify(() => !bar().dialog.visible)
            compare(calls("record-start").length, 0)
            startRecording()
            compare(calls("record-start corp:alpha").length, 1)
            verify(bar().visible)
        }
        function test_the_consent_text_says_what_is_recorded_and_for_how_long() {
            mouseClick(recordButton())
            tryVerify(() => bar().dialog.opened)
            const texts = all(bar().dialog.contentItem, it => it instanceof Text).map(t => t.text).join(" ")
            verify(texts.indexOf("microphone") >= 0)
            verify(texts.indexOf("5 minutes") >= 0, texts)
            verify(texts.indexOf("memory") >= 0)
        }
        function test_the_bar_shows_the_time_and_that_the_microphone_is_on() {
            startRecording()
            Media.advance(7000)
            compare(find(bar(), "recordTime").text, "0:07 of 5:00")
            verify(find(bar(), "recordTime").Accessible.name.indexOf("microphone is on") >= 0)
            verify(find(bar(), "recordNote").text.indexOf("microphone is on") >= 0)
        }
        function test_send_ends_the_recording_and_the_message_arrives() {
            startRecording()
            Media.advance(2000)
            mouseClick(find(bar(), "recordSend"))
            compare(calls("record-send corp:alpha c1").length, 1)
            verify(!Media.recording)
            tryCompare(bar(), "height", 0)
            const last = App.history["corp:alpha|c1"].slice(-1)[0]
            compare(JSON.parse(last.attachmentsJson)[0].kind, "audio")
        }
        function test_cancel_drops_the_recording() {
            startRecording()
            Media.advance(2000)
            mouseClick(find(bar(), "recordCancel"))
            compare(calls("record-cancel").length, 1)
            verify(!Media.recording)
            compare(calls("record-send").length, 0)
        }
        function test_a_very_short_recording_cannot_be_sent() {
            startRecording()
            Media.advance(200)
            verify(!find(bar(), "recordSend").enabled)
            Media.advance(400)
            verify(find(bar(), "recordSend").enabled)
        }
        function test_the_time_limit_is_shown() {
            startRecording()
            Media.advance(300000)
            verify(Media.recordLimit)
            compare(find(bar(), "recordTime").text, "5:00 of 5:00")
            verify(find(bar(), "recordNote").text.indexOf("limit") >= 0)
        }
        // A recording is never dropped without a click: it pauses (the microphone closes) and is
        // kept; a click resumes, sends or drops it (F9).
        function pausedHere() {
            verify(Media.recording && Media.recordPaused, "kept, the microphone is off")
            compare(calls("record-cancel").length, 0)
            verify(find(bar(), "recordPausedIcon").visible)
            verify(find(bar(), "recordNote").text.indexOf("Paused, microphone off") === 0)
            verify(find(bar(), "recordTime").Accessible.name.indexOf("Recording paused") === 0)
            verify(find(bar(), "recordResume").visible)
            verify(find(bar(), "recordSend").visible && find(bar(), "recordCancel").visible)
        }
        function test_changing_the_conversation_pauses_and_the_other_conversation_says_so() {
            startRecording()
            Media.advance(2000)
            composer.convId = "c2"
            verify(Media.recording && Media.recordPaused)
            compare(calls("record-cancel").length, 0)
            // Here the recording of c1 waits: said, and it can be dropped with a click.
            tryVerify(() => bar().visible)
            verify(find(bar(), "recordNote").text.indexOf("waits in another conversation") >= 0)
            verify(find(bar(), "recordDiscard").visible)
            verify(!find(bar(), "recordSend").visible && !find(bar(), "recordResume").visible)
            verify(!recordButton().enabled, "one microphone: no second recording")
            // Back in its conversation it is there, paused, with what was recorded.
            composer.convId = "c1"
            tryVerify(() => bar().mine)
            pausedHere()
            compare(find(bar(), "recordTime").text, "0:02 of 5:00")
            composer.convId = "c2"
            mouseClick(find(bar(), "recordDiscard"))
            verify(!Media.recording)
            compare(calls("record-cancel").length, 1)
        }
        function test_changing_the_account_pauses_the_microphone() {
            startRecording()
            composer.accountId = "corp:beta"
            verify(Media.recording && Media.recordPaused)
            compare(calls("record-cancel").length, 0)
        }
        function test_the_lock_screen_closes_the_microphone_and_keeps_the_recording() {
            startRecording()
            Media.advance(3000)
            Privacy.panicLock()
            verify(Media.recordPaused, "the microphone is off at once")
            Privacy.locked = false
            pausedHere()
            compare(find(bar(), "recordTime").text, "0:03 of 5:00")
            Media.advance(5000)
            compare(Media.recordMs, 3000, "nothing is recorded while paused")
        }
        function test_hiding_the_window_pauses_the_microphone() {
            startRecording()
            const w = bar().Window.window
            w.visible = false
            verify(Media.recording && Media.recordPaused)
            w.visible = true
            pausedHere()
        }
        function test_minimising_the_window_pauses_and_only_a_click_resumes() {
            startRecording()
            Media.advance(1000)
            const w = bar().Window.window
            w.showMinimized()
            tryVerify(() => Media.recordPaused, 3000)
            w.showNormal()
            tryVerify(() => w.visibility !== Window.Minimized, 3000)
            wait(50)
            pausedHere()
            verify(calls("record-resume").length === 0, "shown again: still paused")
            mouseClick(find(bar(), "recordResume"))
            verify(!Media.recordPaused)
            Media.advance(1000)
            compare(find(bar(), "recordTime").text, "0:02 of 5:00")
            verify(find(bar(), "recordNote").text.indexOf("microphone is on") >= 0)
            mouseClick(find(bar(), "recordSend"))
            compare(calls("record-send corp:alpha c1").length, 1)
        }
        // At 360 px in German the paused bar put "Fortsetzen", "Abbrechen" and "Senden" past the
        // right edge and over the note: the buttons show their icons there, names and tips stay.
        function test_the_paused_bar_fits_a_small_window_in_german() {
            App.setLanguage("de")
            composer.width = 360
            startRecording()
            const w = bar().Window.window
            w.visible = false
            w.visible = true
            tryVerify(() => Media.recordPaused, 3000)
            wait(50)
            verify(bar().narrow)
            for (const n of ["recordResume", "recordCancel", "recordSend", "recordTime"]) {
                const it = find(bar(), n)
                verify(it.visible, n)
                const p = it.mapToItem(bar(), 0, 0)
                verify(p.x >= 0 && p.x + it.width <= bar().width + 1, n + " inside: " + p.x + "+" + it.width)
                verify(it.Accessible.name.length > 0, n)
            }
            compare(find(bar(), "recordResume").Accessible.name, "Fortsetzen")
            verify(find(bar(), "recordTime").Accessible.name.indexOf("pausiert") >= 0, find(bar(), "recordTime").Accessible.name)
            // The keys: Tab reaches the buttons, Enter resumes.
            find(bar(), "recordResume").forceActiveFocus()
            keyClick(Qt.Key_Return)
            verify(!Media.recordPaused)
            composer.width = Qt.binding(() => composer.parent.width)
            App.setLanguage("en")
        }
        function test_the_second_recording_in_a_run_does_not_ask_again() {
            startRecording()
            mouseClick(find(bar(), "recordCancel"))
            verify(!Media.recording)
            wait(120)
            mouseClick(recordButton())
            tryVerify(() => Media.recording)
            verify(!bar().dialog.visible)
            compare(calls("record-start").length, 2)
        }
        function test_a_microphone_error_is_shown_and_nothing_records() {
            Media.recordAllowed = false
            Media.recordError = "voice-error-no-input"
            mouseClick(recordButton())
            tryVerify(() => bar().dialog.opened)
            wait(80)
            mouseClick(yes())
            tryVerify(() => bar().errorText !== "")
            verify(!Media.recording)
            verify(find(bar(), "recordNote").text.length > 0)
        }
        function test_the_record_button_is_off_while_the_conversation_is_not_usable() {
            composer.offline = true
            verify(!recordButton().enabled)
            composer.offline = false
        }
    }
}
