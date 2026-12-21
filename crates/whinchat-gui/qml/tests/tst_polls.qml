import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Polls in the pane (mock App, Messaging and Convo): the card in the bubble with its bars and
// counts, voting and closing gated on the capability, and the dialog that creates a poll.
Item {
    width: 900; height: 800

    MessageView { id: view; x: 0; width: 700; height: parent.height; pane: 0 }

    TestCase {
        name: "Polls"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Theme.scale = 1.0; Theme.compact = false
            Messaging.capsOverride = ({})
            Messaging.calls = []
            Convo.calls = []
            Convo.touch()
            App.selectConversation("corp:alpha", "c2")
            wait(80)
        }
        function cleanup() {
            view.actionMenu.close()
            const d = find(view, "pollDialog")
            if (d) d.close()
        }
        function caps(extra) { Messaging.capsOverride = ({ "corp:alpha": extra }) }
        function bubble(id) {
            const list = view.messageList
            for (let i = 0; i < list.count; i++) {
                list.positionViewAtIndex(i, ListView.Contain)
                const b = list.itemAtIndex(i)
                if (b && b.msgId === id)
                    return b
            }
            return null
        }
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
        function press(item) { verify(item); item.forceActiveFocus(); keyClick(Qt.Key_Space) }
        // A real click; the keyboard reaches the options with Tab and Return.
        function click(item) { verify(item); mouseClick(item) }
        function lastCall(op) {
            const c = Convo.calls.filter(x => x.op === op)
            return c.length ? c[c.length - 1] : null
        }
        function poll(extra) {
            return Object.assign({ question: "Lunch?", multiple: false, closed: false, total: 3,
                options: [{ id: "0", text: "Soup", votes: 2, mine: false }, { id: "1", text: "Salad", votes: 1, mine: false }] }, extra || {})
        }
        function mark(id, p) {
            App.mutateMessages("corp:alpha", "c2", list => {
                list.find(m => m.id === id).convoJson = JSON.stringify({ mentionsMe: false, replies: 0, poll: p })
                return list
            })
            wait(50)
        }
        function card(id) {
            const b = bubble(id)
            verify(b)
            return findAll(b, "pollOption").filter(o => o.visible)
        }

        function test_a_message_that_is_no_text_cannot_be_edited() {
            caps({ edit: true })
            const id = "rich1"
            App.mutateMessages("corp:alpha", "c2", list => {
                const m = list.find(x => x.id === id)
                m.fromMe = true
                m.pending = false
                m.failed = false
                return list
            })
            tryVerify(() => bubble(id).canEdit === true)
            App.mutateMessages("corp:alpha", "c2", list => {
                list.find(m => m.id === id).convoJson = JSON.stringify({ editable: false })
                return list
            })
            tryVerify(() => bubble(id).canEdit === false)
        }

        function test_a_plain_message_has_no_card() {
            verify(bubble("rich1"))
            compare(card("rich1").length, 0)
        }
        function test_the_card_shows_options_counts_and_bars() {
            mark("rich1", poll({ options: [{ id: "0", text: "Soup", votes: 2, mine: true }, { id: "1", text: "Salad", votes: 1, mine: false }] }))
            const options = card("rich1")
            compare(options.length, 2)
            compare(findAll(bubble("rich1"), "pollCount").map(c => c.text).join(","), "2,1")
            const bars = findAll(bubble("rich1"), "pollBar")
            verify(bars[0].width > bars[1].width, "the bigger share has the longer bar")
            verify(options[0].mine && !options[1].mine)
            compare(find(bubble("rich1"), "pollTotal").text, "3 votes")
            verify(find(bubble("rich1"), "pollState").text.indexOf("Pick one answer") === 0)
        }
        function test_a_single_choice_vote_sends_the_option_and_taking_it_back_sends_nothing_chosen() {
            caps({ polls: true })
            mark("rich1", poll())
            click(card("rich1")[1])
            const call = lastCall("pollVote")
            verify(call)
            compare(call.account, "corp:alpha")
            compare(call.conv, "c2")
            compare(call.message, "rich1")
            compare(call.options.join(","), "1")
            // The chosen one again withdraws the vote.
            mark("rich1", poll({ options: [{ id: "0", text: "Soup", votes: 2, mine: false }, { id: "1", text: "Salad", votes: 1, mine: true }] }))
            click(card("rich1")[1])
            compare(lastCall("pollVote").options.length, 0)
            // Another one replaces it.
            click(card("rich1")[0])
            compare(lastCall("pollVote").options.join(","), "0")
        }
        function test_the_keyboard_votes_with_return() {
            caps({ polls: true })
            mark("rich1", poll())
            const o = card("rich1")[0]
            compare(o.focusPolicy, Qt.StrongFocus)
            o.forceActiveFocus()
            keyClick(Qt.Key_Return)
            compare(lastCall("pollVote").options.join(","), "0")
        }
        function test_a_multiple_choice_vote_adds_and_removes_one_option() {
            caps({ polls: true })
            mark("rich1", poll({ multiple: true, options: [{ id: "0", text: "Soup", votes: 2, mine: true },
                { id: "1", text: "Salad", votes: 1, mine: false }, { id: "2", text: "Pizza", votes: 0, mine: false }] }))
            click(card("rich1")[2])
            compare(lastCall("pollVote").options.join(","), "0,2")
            click(card("rich1")[0])
            compare(lastCall("pollVote").options.length, 0)
            verify(find(bubble("rich1"), "pollState").text.indexOf("Pick one or more") === 0)
        }
        function test_without_the_capability_the_result_shows_and_nothing_can_be_voted() {
            caps({ polls: false })
            mark("rich1", poll())
            const options = card("rich1")
            compare(options.length, 2)
            verify(!options[0].enabled)
            verify(!find(bubble("reply1"), "pollClose") || !find(bubble("reply1"), "pollClose").visible)
            compare(Convo.calls.filter(c => c.op === "pollVote").length, 0)
        }
        function test_a_closed_poll_takes_no_vote_and_says_so() {
            caps({ polls: true })
            mark("rich1", poll({ closed: true }))
            verify(!card("rich1")[0].enabled)
            compare(find(bubble("rich1"), "pollState").text, "The poll is closed.")
        }
        function test_only_the_author_sees_the_close_button_and_it_closes() {
            caps({ polls: true })
            mark("rich1", poll())
            mark("reply1", poll())
            verify(!find(bubble("rich1"), "pollClose").visible, "somebody else's poll")
            const button = find(bubble("reply1"), "pollClose")
            verify(button.visible)
            press(button)
            const call = lastCall("pollClose")
            compare(call.message, "reply1")
            compare(call.conv, "c2")
            // A closed own poll has no button.
            mark("reply1", poll({ closed: true }))
            verify(!find(bubble("reply1"), "pollClose").visible)
        }
        function test_a_deleted_message_shows_no_card() {
            mark("gone1", poll())
            compare(card("gone1").length, 0)
        }

        // ---- the dialog ----
        function open() {
            caps({ polls: true })
            const button = find(view, "pollButton")
            verify(button.visible)
            press(button)
            const d = find(view, "pollDialog")
            tryVerify(() => d.opened)
            return d
        }
        function test_the_button_is_only_there_with_the_capability() {
            caps({ polls: false })
            verify(!find(view, "pollButton").visible)
            caps({ polls: true })
            verify(find(view, "pollButton").visible)
        }
        function test_the_dialog_needs_a_question_and_two_different_answers() {
            const d = open()
            const submit = find(d, "pollSubmit")
            verify(!submit.enabled)
            d.questionField.text = "Tea or coffee?"
            d.setAnswer(0, "Tea")
            verify(!submit.enabled, "one answer is no poll")
            d.setAnswer(1, " Tea ")
            verify(!submit.enabled, "equal answers")
            verify(find(d, "pollDuplicates").visible)
            d.setAnswer(1, "Coffee")
            verify(submit.enabled)
            verify(!find(d, "pollDuplicates").visible)
            d.questionField.text = "  "
            verify(!submit.enabled, "no question")
        }
        function test_answers_can_be_added_up_to_ten_and_removed_down_to_two() {
            const d = open()
            compare(findAll(d, "pollAnswer").length, 2)
            verify(!find(d, "pollRemove").visible, "two is the least")
            for (let i = 0; i < 12; i++) {
                const add = find(d, "pollAdd")
                if (add.visible)
                    add.clicked()
            }
            compare(d.answers.length, 10)
            verify(!find(d, "pollAdd").visible)
            findAll(d, "pollRemove")[0].clicked()
            compare(d.answers.length, 9)
            verify(find(d, "pollAdd").visible)
        }
        function test_sending_trims_and_hands_the_poll_to_the_core() {
            const d = open()
            d.questionField.text = "  Tea or coffee? "
            d.setAnswer(0, " Tea ")
            d.setAnswer(1, "Coffee")
            d.answers = d.answers.concat([""])
            find(d, "pollMultiple").value = true
            verify(find(d, "pollSubmit").enabled, "an empty extra answer does not count")
            press(find(d, "pollSubmit"))
            const call = lastCall("pollCreate")
            verify(call)
            compare(call.account, "corp:alpha")
            compare(call.conv, "c2")
            compare(call.question, "Tea or coffee?")
            compare(call.options.join("|"), "Tea|Coffee")
            compare(call.multiple, true)
            tryVerify(() => !d.visible)
        }
        function test_the_dialog_starts_empty_each_time() {
            let d = open()
            d.questionField.text = "left over"
            d.setAnswer(0, "x")
            d.close()
            tryVerify(() => !d.visible)
            d = open()
            compare(d.questionField.text, "")
            compare(d.answers.join(""), "")
        }
    }
}
