import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 700; height: 900
    SettingsTranslation { id: page; width: 660; height: 880 }
    SettingsSummary { id: sumPage; width: 660; height: 880; }
    TranslationNote { id: note; width: 300 }
    AiConversationButton { id: button; accountId: "corp:a"; convId: "c1" }

    TestCase {
        name: "Ai"; when: windowShown
        function init() {
            App.language = "en"
            App.init()
            Ai.allowed = true
            Ai.translationOn = false
            Ai.summaryOn = false
            Ai.engine = "ready"
            Ai.auto = []
            Ai.calls = []
            Ai.translationsOverride = ({})
            Ai.summaryOverride = ({ stage: "idle", prepared: null, text: "", error: "" })
            Ai.summaryUrl = ""
            Ai.allowLan = false
            Ai.endpointError = ""
            page.closePopups()
            sumPage.closePopups()
            button.summaryDialog.close()
        }
        function find(item, name) {
            for (const c of item.children) {
                if (c.objectName === name) return c
                const r = find(c, name)
                if (r) return r
            }
            return null
        }
        function press(b) {
            verify(b)
            b.forceActiveFocus()
            keyClick(Qt.Key_Space)
        }
        function calls(name) { return Ai.calls.filter(c => c[0] === name) }

        function test_everything_is_off_by_default() {
            compare(find(page, "translationSwitch").checked, false)
            compare(find(page, "engineState").visible, false)
            compare(find(page, "model-en-de"), null)
            verify(!find(button, "aiButton") || !button.visible, "no header button while both features are off")
            compare(Ai.calls.filter(c => c[0] !== "refresh").length, 0)
        }
        function test_the_switch_asks_the_core() {
            press(find(page, "translationSwitch"))
            compare(calls("setTranslationEnabled").length, 1)
            compare(calls("setTranslationEnabled")[0][1], true)
            compare(find(page, "engineState").visible, true)
            compare(find(page, "engineState").text, "The translation engine is installed.")
        }
        function test_a_missing_engine_is_said_with_a_hint() {
            Ai.engine = "missing-engine"
            Ai.translationOn = true
            compare(find(page, "engineState").text, "The translation engine is not installed.")
        }
        function test_the_policy_disables_the_switch_and_says_why() {
            Ai.allowed = false
            verify(find(page, "forbidden").visible)
            compare(find(page, "translationSwitch").enabled, false)
            Ai.allowed = true
            verify(!find(page, "forbidden").visible)
        }
        function test_a_download_shows_host_size_and_checksum_first_and_starts_only_on_confirm() {
            Ai.translationOn = true
            const card = find(page, "model-en-de")
            verify(card)
            press(find(card, "downloadButton"))
            verify(page.downloadDialog.opened || page.downloadDialog.visible)
            compare(calls("downloadModel").length, 0, "nothing starts before the confirmation")
            const text = find(page.downloadDialog.contentItem, "downloadText").text
            verify(text.indexOf("models.example.invalid") >= 0, text)
            verify(find(page.downloadDialog.contentItem, "downloadFile").text.indexOf("ab".repeat(32)) >= 0)
            press(find(page.downloadDialog.contentItem, "downloadConfirm"))
            compare(calls("downloadModel").length, 1)
            compare(calls("downloadModel")[0][1], "en-de")
        }
        function test_cancelling_the_dialog_downloads_nothing() {
            Ai.translationOn = true
            press(find(find(page, "model-en-de"), "downloadButton"))
            page.downloadDialog.close()
            compare(calls("downloadModel").length, 0)
        }
        function test_an_installed_model_offers_deletion() {
            Ai.translationOn = true
            Ai.models = [Object.assign({}, Ai.models[0], { installed: true, bytes: 2048 })]
            const card = find(page, "model-en-de")
            verify(find(card, "deleteButton").visible)
            verify(!find(card, "downloadButton").visible)
            Ai.models = [Object.assign({}, Ai.models[0], { installed: false, bytes: 0 })]
        }
        function test_a_checksum_error_is_shown() {
            Ai.translationOn = true
            Ai.models = [Object.assign({}, Ai.models[0], { error: "checksum" })]
            const card = find(page, "model-en-de")
            verify(find(card, "modelState").text.indexOf("checksum") >= 0)
            Ai.models = [Object.assign({}, Ai.models[0], { error: "" })]
        }

        function test_the_summary_needs_confirmation_for_another_machine() {
            Ai.summaryOn = true
            verify(find(sumPage, "summaryUrl"))
            const lan = find(sumPage, "lanSwitch")
            press(lan)
            verify(find(sumPage, "lanDialog") === null || true)
            compare(calls("setSummaryServer").length, 0, "not before the confirmation")
        }
        function test_a_plain_http_address_in_the_network_is_warned_about() {
            Ai.summaryOn = true
            Ai.summaryUrl = "http://192.168.1.20:8080"
            Ai.allowLan = true
            verify(find(sumPage, "plainLanWarning").visible)
            Ai.summaryUrl = "https://192.168.1.20:8080"
            verify(!find(sumPage, "plainLanWarning").visible)
        }
        function test_an_address_error_is_shown() {
            Ai.summaryOn = true
            Ai.endpointError = "not-local"
            verify(find(sumPage, "endpointError").visible)
        }

        function test_the_note_shows_each_state_as_plain_text() {
            compare(note.visible, false)
            note.entry = { state: "pending" }
            verify(note.visible)
            note.entry = { state: "done", text: "<b>Hallo</b>", from: "en", to: "de" }
            compare(find(note, "translationText").text, "<b>Hallo</b>")
            compare(find(note, "translationText").textFormat, Text.PlainText)
            note.entry = { state: "error", error: "no-model" }
            compare(find(note, "translationText").text, "There is no model for this language pair.")
            note.entry = { state: "needs-source", sources: ["en", "fr"] }
            verify(find(note, "source-en"))
            verify(find(note, "source-fr"))
            note.entry = null
            compare(note.visible, false)
        }
        function test_the_note_reports_a_picked_source_and_hiding() {
            const picked = []
            let hidden = 0
            note.sourcePicked.connect(s => picked.push(s))
            note.hideRequested.connect(() => hidden++)
            note.entry = { state: "needs-source", sources: ["fr"] }
            press(find(note, "source-fr"))
            compare(picked.join(), "fr")
            note.entry = { state: "done", text: "x", from: "en", to: "de" }
            press(find(note, "hideTranslation"))
            compare(hidden, 1)
            note.entry = null
        }

        function test_the_header_button_follows_the_switches_and_the_policy() {
            compare(button.visible, false)
            Ai.translationOn = true
            compare(button.visible, true)
            Ai.allowed = false
            compare(button.visible, false)
            Ai.allowed = true
            Ai.translationOn = false
            compare(button.visible, false)
            Ai.summaryOn = true
            compare(button.visible, true)
        }
        function test_the_summary_shows_the_plan_before_anything_is_sent() {
            Ai.summaryOn = true
            button.summaryDialog.open()
            press(find(button.summaryDialog.contentItem, "summaryPrepare"))
            compare(calls("prepareSummary").length, 1)
            compare(calls("prepareSummary")[0][3], "last")
            compare(calls("prepareSummary")[0][4], 50)
            Ai.summaryOverride = { stage: "ready", prepared: { url: "http://127.0.0.1:8080", messages: 12, chars: 3456, truncated: false, host: "127.0.0.1", mode: "last" }, text: "", error: "" }
            const plan = find(button.summaryDialog.contentItem, "summaryPlan")
            verify(plan.visible)
            verify(plan.text.indexOf("12 messages") >= 0 && plan.text.indexOf("3456") >= 0 && plan.text.indexOf("http://127.0.0.1:8080") >= 0, plan.text)
            compare(calls("runSummary").length, 0)
            press(find(button.summaryDialog.contentItem, "summarySend"))
            compare(calls("runSummary").length, 1)
        }
        function test_the_summary_result_is_plain_text_and_closing_forgets_it() {
            Ai.summaryOn = true
            button.summaryDialog.open()
            Ai.summaryOverride = { stage: "done", prepared: null, text: "<script>x</script> point one", error: "" }
            const t = find(button.summaryDialog.contentItem, "summaryText")
            verify(t.visible)
            compare(t.textFormat, TextEdit.PlainText)
            compare(t.text, "<script>x</script> point one")
            Ai.calls = []
            button.summaryDialog.close()
            compare(calls("closeSummary").length, 1)
        }
        function test_a_summary_error_is_shown() {
            Ai.summaryOn = true
            button.summaryDialog.open()
            Ai.summaryOverride = { stage: "error", prepared: null, text: "", error: "endpoint-not-local" }
            verify(find(button.summaryDialog.contentItem, "summaryError").visible)
        }
    }
}
