import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Conversations: the "@ me" view and its badge in the rail (mock App and Convo).
Item {
    width: 1000; height: 700

    MentionsView { id: view }
    Rail { id: rail; x: 0; y: 0; width: 120; height: 500 }
    SignalSpy { id: asked; target: rail; signalName: "mentionsRequested" }
    SignalSpy { id: opened; target: view; signalName: "openRequested" }

    TestCase {
        name: "Convo"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Convo.mentionList = []; Convo.quietConvs = []; Convo.seenAccounts = {}; Convo.seenConvs = {}
            Convo.calls = []; Convo.mentionsOpened = false; Convo.touch()
            opened.clear(); asked.clear()
            wait(30)
        }
        function cleanup() { view.close() }
        function mention(conv, id, at, extra) {
            return Object.assign({ accountId: "corp:alpha", convId: conv, messageId: id, sender: "Ada",
                                   snippet: "Hello @me " + id, sentAtMs: at, title: "Chat " + conv }, extra || {})
        }
        function lastCall(op) {
            const c = Convo.calls.filter(x => x.op === op)
            return c.length ? c[c.length - 1] : null
        }
        function findAll(root, name) {
            const out = []
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                if (it.objectName === name) out.push(it)
                for (const c of (it.children || [])) walk(c)
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return out
        }
        function findNamed(root, name) { return findAll(root, name)[0] || null }
        function press(button) { verify(button); button.forceActiveFocus(); keyClick(Qt.Key_Space) }

        function test_the_view_tells_the_core_when_it_opens_and_closes() {
            view.show()
            tryVerify(() => view.opened)
            verify(lastCall("mentionsOpen"))
            compare(Convo.mentionsOpened, true)
            view.close()
            tryVerify(() => !view.visible)
            verify(lastCall("mentionsClose"))
        }
        function test_an_empty_list_says_so() {
            view.show()
            tryVerify(() => view.opened)
            compare(view.groups.length, 0)
            verify(!view.list.visible)
        }
        function test_mentions_are_grouped_by_conversation_newest_first() {
            const now = Date.now()
            Convo.mentionList = [mention("c1", "m1", now - 5000), mention("c2", "m2", now - 1000),
                                 mention("c1", "m3", now - 2000)]
            Convo.touch()
            view.show()
            tryVerify(() => view.opened)
            compare(view.groups.length, 2)
            compare(view.groups[0].convId, "c2")
            compare(view.groups[1].convId, "c1")
            compare(view.groups[1].items[0].messageId, "m3")
            compare(view.groups[1].items[1].messageId, "m1")
            compare(view.groups[1].unseen, 2)
        }
        function test_a_row_opens_the_message_and_marks_its_conversation_seen() {
            Convo.mentionList = [mention("c1", "m1", Date.now() - 1000)]
            Convo.touch()
            view.show()
            tryVerify(() => view.opened)
            tryVerify(() => view.list.count === 1)
            // The model is rebuilt whenever the JSON changes: look the row up again.
            tryVerify(() => { const r = findNamed(view, "mentionRow"); return r && r.width > 100 })
            press(findNamed(view, "mentionRow"))
            compare(opened.count, 1)
            compare(opened.signalArguments[0][0], "corp:alpha")
            compare(opened.signalArguments[0][1], "c1")
            compare(opened.signalArguments[0][2], "m1")
            compare(lastCall("mentionsSeen").conv, "c1")
            tryVerify(() => !view.visible)
        }
        function test_a_row_answers_the_press_action_of_a_screen_reader() {
            Convo.mentionList = [mention("c1", "m1", Date.now() - 1000)]
            Convo.touch()
            view.show()
            tryVerify(() => view.opened)
            tryVerify(() => { const r = findNamed(view, "mentionRow"); return r && r.width > 100 })
            findNamed(view, "mentionRow").Accessible.pressAction()
            compare(opened.count, 1)
            compare(opened.signalArguments[0][2], "m1")
        }
        function test_mark_as_seen_clears_the_unseen_count_of_one_conversation() {
            const now = Date.now()
            Convo.mentionList = [mention("c1", "m1", now - 5000), mention("c2", "m2", now - 4000)]
            Convo.touch()
            view.show()
            tryVerify(() => view.opened)
            compare(Convo.mentionsCount, 2)
            Convo.mentionsSeen("corp:alpha", "c1")
            compare(Convo.mentionsCount, 1)
            compare(lastCall("mentionsSeen").conv, "c1")
            compare(view.groups.find(g => g.convId === "c1").unseen, 0)
            compare(view.groups.find(g => g.convId === "c2").unseen, 1)
        }
        function test_mark_all_as_seen_clears_the_badge() {
            const now = Date.now()
            Convo.mentionList = [mention("c1", "m1", now - 5000), mention("c2", "m2", now - 4000)]
            Convo.touch()
            view.show()
            tryVerify(() => view.opened)
            press(findNamed(view, "markAllSeen"))
            compare(lastCall("mentionsSeen").account, "")
            compare(Convo.mentionsCount, 0)
        }
        function test_quiet_conversations_are_listed_but_do_not_count() {
            const now = Date.now()
            Convo.quietConvs = ["corp:alpha|c2"]
            Convo.mentionList = [mention("c1", "m1", now - 5000), mention("c2", "m2", now - 4000)]
            Convo.touch()
            compare(Convo.mentionsCount, 1)
            view.show()
            tryVerify(() => view.opened)
            compare(view.groups.length, 2)
            compare(view.groups.find(g => g.convId === "c2").quiet, true)
        }
        function test_the_rail_shows_the_badge_and_asks_for_the_view() {
            const badge = findNamed(rail, "mentionsBadge")
            verify(badge)
            verify(!badge.visible)
            Convo.addMention(mention("c1", "m1", Date.now()))
            tryVerify(() => badge.visible)
            Convo.addMention(mention("c2", "m2", Date.now()))
            compare(Convo.mentionsCount, 2)
            asked.clear()
            press(findNamed(rail, "mentionsButton"))
            compare(asked.count, 1)
        }
    }
}
