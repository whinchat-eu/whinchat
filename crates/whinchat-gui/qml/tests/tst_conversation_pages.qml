import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The conversation list in pages (the end asks for more and says that the list goes on) and the
// title search with its "search the servers" step.
Item {
    width: 320; height: 600
    ConversationList {
        id: cl
        width: 300; height: 300
    }
    SearchResults {
        id: results
        y: 300; width: 300; height: 300
        visible: false
        property string chosenConv: ""
        onConversationChosen: (a, c) => chosenConv = c
    }

    TestCase {
        name: "ConversationPages"; when: windowShown
        function row(i) {
            return { key: "a1|c" + i, accountId: "a1", convId: "c" + i, title: "Conv " + i, kind: "group",
                     preview: "", lastActivityMs: 1000000 - i, unread: 0, muted: false, markedUnread: false,
                     accountColor: "#3A6593", accountAbbr: "AA", accountName: "Account a1", level: "encrypted" }
        }
        function rows(from, to) {
            const l = []
            for (let i = from; i < to; i++)
                l.push(row(i))
            return l
        }
        function listView() {
            return cl.children.find(c => c instanceof ListView)
        }
        function find(item, pred) {
            for (const c of item.children) {
                if (pred(c)) return c
                const r = find(c, pred)
                if (r) return r
            }
            return null
        }
        function init() {
            App.load("en")
            App.init()
            App.moreConvs = []
            App.loadMoreCalls = 0
            App.convSearchJson = ""
            App.serverQuery = ""
            results.visible = false
            results.query = ""
            results.chosenConv = ""
        }

        function test_the_end_of_the_list_loads_more_and_says_so() {
            App.setConversations(rows(0, 60))
            App.moreConvs = rows(60, 130)
            wait(100)
            const v = listView()
            compare(v.count, 60)
            const more = find(v, c => c.objectName === "conversationsMore")
            verify(more && more.visible, "the list says it goes on")
            compare(more.text, "Loading more conversations …")
            v.positionViewAtEnd()
            tryCompare(App, "loadMoreCalls", 1)
            tryCompare(v, "count", 110)
            v.positionViewAtEnd()
            tryCompare(App, "loadMoreCalls", 2)
            tryCompare(v, "count", 130)
            verify(!App.conversationsMore)
            verify(!more.visible, "no fake end, but no false promise either")
            v.positionViewAtBeginning()
            wait(50)
            v.positionViewAtEnd()
            wait(100)
            compare(App.loadMoreCalls, 2, "nothing more to ask for")
        }

        function test_the_title_search_asks_the_servers_on_demand() {
            App.setConversations(rows(0, 50))
            App.moreConvs = rows(50, 200)
            results.visible = true
            results.query = "conv 17"
            tryVerify(() => results.convHits.length === 1, 2000)
            compare(results.convHits[0].convId, "c17")
            results.query = "conv 170"
            tryVerify(() => results.convServer && results.convHits.length === 0, 2000)
            compare(App.serverQuery, "", "nothing went to a service yet")
            const button = find(results, c => c.objectName === "searchServerButton")
            verify(button && button.visible)
            compare(button.text, "Search all conversations on the servers")
            mouseClick(button)
            compare(App.serverQuery, "conv 170")
            tryVerify(() => results.convHits.length === 1)
            verify(results.convHits[0].fromServer)
            verify(!button.visible, "asked once")
            verify(find(results, c => c.text === "found on the server"))
            const found = find(results, c => c.text === "Conv 170")
            verify(found)
            waitForRendering(results)
            mouseClick(found)
            compare(results.chosenConv, "c170")
        }

        function test_without_hits_the_servers_say_so() {
            App.setConversations(rows(0, 5))
            results.visible = true
            results.query = "nothing like this"
            tryVerify(() => results.convServer, 2000)
            waitForRendering(results)
            mouseClick(find(results, c => c.objectName === "searchServerButton"))
            tryVerify(() => {
                const t = find(results, c => c.text === "The servers found no other conversations with this name.")
                return t !== null && t.visible
            }, 2000)
        }
        function test_a_failed_server_search_is_an_error_with_a_retry() {
            results.visible = true
            results.query = "room"
            App.convSearchJson = JSON.stringify({ query: "room", running: false, server: true, asked: true,
                                                  narrow: false, failed: ["Demo Alpha"], hits: [] })
            tryVerify(() => {
                const t = find(results, c => c.text === "The search failed on Demo Alpha. Check the connection and search again.")
                return t !== null && t.visible
            }, 2000)
            verify(!find(results, c => c.text === "The servers found no other conversations with this name."))
            const button = find(results, c => c.objectName === "searchServerButton")
            verify(button && button.visible, "the person can search again")
        }
        function test_a_long_button_label_wraps_inside_a_narrow_sidebar() {
            App.setConversations(rows(0, 5))
            results.visible = true
            results.width = 180
            results.query = "nothing like this"
            tryVerify(() => results.convServer, 2000)
            const button = find(results, c => c.objectName === "searchServerButton")
            verify(button && button.visible)
            waitForRendering(results)
            const label = find(button, c => c.text === button.text && c !== button)
            const left = label.mapToItem(button, 0, 0).x
            results.width = 300
            verify(left >= 0, "left edge " + left)
            verify(left + label.width <= button.width, (left + label.width) + " > " + button.width)
            verify(label.lineCount > 1, "wrapped")
        }
        function test_with_more_hits_than_given_the_person_types_more() {
            results.visible = true
            results.query = "room"
            App.convSearchJson = JSON.stringify({ query: "room", running: false, server: true, asked: true,
                                                  narrow: true, hits: [] })
            tryVerify(() => {
                const t = find(results, c => c.text === "Many conversations match: type more of the name.")
                return t !== null && t.visible
            }, 2000)
        }
    }
}
