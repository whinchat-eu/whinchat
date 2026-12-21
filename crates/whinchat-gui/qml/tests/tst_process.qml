import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The helper process of an account in the lists, the account settings and the composer, and
// the upward scroll of the history.
Item {
    id: top
    width: 600; height: 500
    ConversationList { id: cl; x: 0; width: 300; height: 300 }
    AccountRow { id: row; x: 300; width: 300; model: ({ accountId: "a1", label: "Demo Alpha", name: "Demo Alpha", kind: "work",
        state: "connected", level: "encrypted", color: "#3A6593", abbr: "DA", processState: "", processText: "", processTip: "" }) }
    ProcessSection { id: section; x: 300; y: 150; width: 300; model: ({ accountId: "a1", label: "Demo Alpha", processState: "running",
        processText: "", processTip: "", processRestarts: 0, sandboxSummary: "" }) }
    MessageView { id: mv; x: 0; y: 300; width: 600; height: 200 }

    TestCase {
        name: "Process"; when: windowShown
        function init() { App.load("en"); App.init() }
        function children(item, pred, out) {
            for (let i = 0; i < item.children.length; i++) {
                const c = item.children[i]
                if (pred(c)) out.push(c)
                children(c, pred, out)
            }
            return out
        }
        function find(item, pred) { return children(item, pred, [])[0] || null }
        function texts(item) { return children(item, c => c.text !== undefined && c.visible, []).map(c => c.text).join("|") }

        function test_the_conversations_of_a_restarting_account_stay_and_are_marked() {
            const a = App.accounts[0].accountId
            const count = cl.children.find(c => c instanceof ListView).count
            verify(count > 0)
            App.setProcess(a, "restarting")
            wait(100)
            const view = cl.children.find(c => c instanceof ListView)
            compare(view.count, count, "nothing disappears")
            const item = find(view, c => c.stale === true)
            verify(item !== null, "a conversation of the account is marked")
            verify(item.opacity < 1)
            App.setProcess(a, "running", 0)
            wait(100)
            verify(find(view, c => c.stale === true) === null, "unmarked when it runs")
        }

        function test_the_account_row_says_what_is_wrong() {
            const m = Object.assign({}, row.model)
            m.processState = "restarting"
            m.processText = "The background program of this account stopped."
            m.processTip = "Restarts: 1"
            row.model = m
            verify(row.procIssue)
            verify(texts(row).indexOf("The background program of this account stopped.") >= 0)
            verify(row.Accessible.name.indexOf("stopped") >= 0)
            m.processState = "running"
            row.model = Object.assign({}, m)
            verify(!row.procIssue)
        }

        function test_the_sandbox_line_is_the_translated_text_of_the_core() {
            const m = Object.assign({}, section.model)
            verify(texts(section).indexOf("Sandbox: not reported yet.") >= 0, "nothing known yet")
            m.sandboxSummary = "Sandbox active: files and system calls restricted."
            section.model = Object.assign({}, m)
            const t = texts(section)
            verify(t.indexOf("Sandbox active: files and system calls restricted.") >= 0, t)
            verify(t.indexOf("not reported") < 0)
            verify(t.indexOf("landlock") < 0, "no raw report line")
        }

        function test_the_composer_waits_and_keeps_what_was_typed() {
            const a = App.accounts[0]
            App.selectConversation(a.accountId, "c1")
            wait(100)
            const composer = mv.composerItem
            composer.input.text = "a draft"
            verify(composer.usable)
            App.setProcess(a.accountId, "restarting")
            wait(100)
            verify(!composer.usable, "disabled while the process does not run")
            compare(composer.input.text, "a draft", "the text stays")
            verify(texts(composer).indexOf("What you type stays here") >= 0, "a hint says why")
            composer.send()
            compare(composer.input.text, "a draft", "nothing is sent and nothing is cleared")
            App.setProcess(a.accountId, "running", 0)
            wait(100)
            verify(composer.usable)
            composer.send()
            compare(composer.input.text, "", "sent once it runs")
        }

        function test_scrolling_to_the_top_loads_older_messages_and_keeps_the_place() {
            const a = App.accounts[0]
            App.selectConversation(a.accountId, "c1")
            wait(100)
            App.olderLeft = 30
            App.stamp++
            const list = mv.messageList
            const before = list.count
            list.contentY = list.originY - list.topMargin
            wait(300)
            verify(list.count > before, "older messages arrived")
            // The first message that was shown stays in view, not the new top.
            verify(list.contentY > list.originY - list.topMargin, "the view did not jump to the new top")
        }
    }
}
