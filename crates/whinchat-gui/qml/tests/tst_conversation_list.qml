import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 300; height: 400
    ConversationList {
        id: cl
        anchors.fill: parent
        property string lastAccount: ""
        property string lastConv: ""
        onChosen: (a, c) => { lastAccount = a; lastConv = c }
    }

    TestCase {
        name: "Convs"; when: windowShown
        function row(i, account, color) {
            return { key: account + "|c" + i, accountId: account, convId: "c" + i, title: "Conv " + i, kind: "direct",
                     preview: "p" + i, lastActivityMs: Date.now() - i * 60000, unread: 0, muted: false,
                     accountColor: color || "#3A6593", accountAbbr: "AA", accountName: "Account " + account, level: "encrypted" }
        }
        function convs(n, first) {
            const l = []
            for (let i = 0; i < n; i++)
                l.push(row(i, i % 2 === 0 ? "a1" : "a2", i % 2 === 0 ? "#3A6593" : "#C2570C"))
            if (first !== undefined) l.unshift(l.splice(first, 1)[0])
            return l
        }
        function listView() {
            return cl.children.find(c => c instanceof ListView)
        }
        function init() { App.load("en"); App.init() }

        function test_scroll_and_keys() {
            App.setConversations(convs(40))
            wait(100)
            const v = listView()
            compare(v.count, 40)
            v.contentY = 500
            wait(100)
            App.setConversations(convs(40, 7))   // c7 got a message and moved up
            wait(100)
            compare(v.contentY, 500, "scroll kept")
            cl.focusList()
            keyClick(Qt.Key_Down)
            keyClick(Qt.Key_Return)
            compare(cl.lastConv, "c0", "the moved row c7 is first, so the second row is c0")
        }
        function test_filter() {
            App.setConversations(convs(40))
            wait(100)
            const v = listView()
            cl.filter = "conv 1"
            wait(50)
            compare(v.count, 11)
            cl.filter = "account a2"          // matches the account label
            wait(50)
            compare(v.count, 20)
            cl.filter = "nothing like this"
            wait(50)
            compare(v.count, 0)
            cl.filter = ""
            wait(50)
            compare(v.count, 40)
            App.setConversations([])
            wait(50)
            compare(v.count, 0)
        }
        function test_choose_gives_account_and_conversation() {
            App.setConversations([row(1, "a2")])
            wait(50)
            cl.focusList()
            keyClick(Qt.Key_Down)
            keyClick(Qt.Key_Return)
            compare(cl.lastAccount, "a2")
            compare(cl.lastConv, "c1")
        }
        function test_account_badge_only_with_several_accounts() {
            App.init()
            verify(cl.multiAccount, "the demo has four accounts")
        }
    }
}
