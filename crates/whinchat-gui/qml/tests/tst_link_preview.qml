import QtQuick
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 400; height: 200
    LinkPreviewCard { id: card; url: "https://news.example.invalid/story?id=7"; width: 360 }

    TestCase {
        name: "LinkPreview"; when: windowShown
        function find(item, name) {
            for (const c of item.children) {
                if (c.objectName === name) return c
                const r = find(c, name)
                if (r) return r
            }
            return null
        }
        function init() {
            App.language = "en"
            App.init()
            LinkPreviews.reset()
        }

        function test_nothing_is_requested_before_the_click_and_the_host_is_shown() {
            compare(LinkPreviews.calls.length, 0)
            verify(card.visible)
            compare(find(card, "previewHost").text, "news.example.invalid")
            verify(find(card, "previewButton").visible)
        }
        function test_the_click_requests_exactly_this_link_once() {
            const b = find(card, "previewButton")
            b.clicked()
            compare(LinkPreviews.calls.length, 1)
            compare(LinkPreviews.calls[0], "https://news.example.invalid/story?id=7")
            compare(card.phase, "loading")
            verify(!find(card, "previewButton").visible)
        }
        function test_the_switch_off_hides_the_card_and_never_requests() {
            LinkPreviews.setEnabled(false)
            verify(!card.visible)
            compare(LinkPreviews.calls.length, 0)
        }
        function test_a_failure_says_why_and_offers_a_retry() {
            LinkPreviews.results = { "https://news.example.invalid/story?id=7": { state: "failed", host: "news.example.invalid", error: "limit" } }
            LinkPreviews.revision++
            compare(card.phase, "failed")
            verify(find(card, "previewHost").text.length > 0)
            verify(find(card, "previewHost").text !== "preview-error-limit")
            verify(find(card, "previewButton").visible)
        }
        function test_a_result_shows_the_title_and_closes() {
            LinkPreviews.results = { "https://news.example.invalid/story?id=7": {
                state: "done", host: "news.example.invalid", pageHost: "news.example.invalid",
                title: "A title", description: "A text", site: "Example" } }
            LinkPreviews.revision++
            compare(card.phase, "done")
            verify(!find(card, "previewButton").visible)
            find(card, "previewClose").clicked()
            compare(card.phase, "idle")
        }
    }
}
