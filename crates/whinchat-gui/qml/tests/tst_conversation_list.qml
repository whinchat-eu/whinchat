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
                     preview: "p" + i, lastActivityMs: Date.now() - i * 60000, unread: 0, muted: false, markedUnread: false,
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
        // The rows for the keys are built when a key needs them: they follow the filter and new rows.
        function test_keys_follow_the_filter_and_new_rows() {
            App.setConversations(convs(40))
            wait(50)
            cl.filter = "conv 3"
            wait(50)
            verify(cl.pick(0))
            compare(cl.lastConv, "c3")
            verify(cl.pick(1))
            compare(cl.lastConv, "c30")
            const more = convs(40)
            more.unshift(row(300, "a1"))
            App.setConversations(more)
            wait(50)
            verify(cl.pick(0))
            compare(cl.lastConv, "c300", "a new matching row counts")
            cl.filter = ""
            wait(50)
            compare(cl.shownRows().length, 41, "every row is back")
            const hot = convs(3)
            hot[2].unread = 2
            App.setConversations(hot)
            wait(50)
            verify(cl.nextUnread())
            compare(cl.lastConv, "c2")
            App.setConversations([])
            wait(50)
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
        function test_a_marked_unread_conversation_shows_a_dot_and_counts_for_the_next_unread_key() {
            const r = row(1, "a2"); r.markedUnread = true
            const first = row(0, "a1"); first.markedUnread = false
            App.setConversations([first, r])
            wait(50)
            const item = listView().itemAtIndex(1)
            verify(item.dotOnly)
            verify(findChild(item, "markedUnreadDot").visible)
            verify(item.Accessible.name.indexOf("Marked as unread") >= 0, item.Accessible.name)
            verify(!listView().itemAtIndex(0).dotOnly)
            verify(cl.nextUnread())
            compare(cl.lastConv, "c1")
        }
        function test_a_conversation_with_a_draft_shows_a_pencil_except_when_it_is_open() {
            App.setConversations([row(0, "a1"), row(1, "a2"), row(2, "a1")])
            Messaging.drafts = ({ "a2|c1": { text: "later", picked: [], replyTo: "" },
                                  "a1|c2": { text: "open one", picked: [], replyTo: "" } })
            App.currentKey = "a1|c2"
            wait(50)
            const plain = listView().itemAtIndex(0), drafted = listView().itemAtIndex(1), open = listView().itemAtIndex(2)
            verify(drafted.hasDraft, Messaging.draftKeysJson)
            verify(findChild(drafted, "draftMark").visible)
            verify(drafted.Accessible.name.indexOf("Draft") >= 0, drafted.Accessible.name)
            verify(drafted.Accessible.name.indexOf("later") < 0, "the text of the draft is not in the list")
            verify(!plain.hasDraft && !findChild(plain, "draftMark").visible)
            verify(plain.Accessible.name.indexOf("Draft") < 0)
            // The open conversation shows its draft in the composer, not as a mark.
            verify(open.hasDraft && open.selected)
            verify(!findChild(open, "draftMark").visible)
            // The draft is sent or emptied: the mark goes.
            Messaging.saveDraft("a2", "c1", "", "[]", "")
            wait(20)
            verify(!findChild(drafted, "draftMark").visible)
            Messaging.drafts = ({})
            App.currentKey = ""
        }
        function test_the_menu_marks_as_unread_or_read_and_mutes_for_a_time() {
            Comfort.reset()
            const r = row(1, "a2"); r.unread = 3
            App.setConversations([row(0, "a1"), r])
            wait(50)
            cl.focusList()
            listView().currentIndex = 0
            keyClick(Qt.Key_Menu)
            const mark = findChild(cl, "markUnreadItem")
            verify(mark, "the menu has the entry")
            verify(mark.text.indexOf("Mark as unread") === 0, mark.text)
            mark.triggered()
            compare(Comfort.calls.pop(), ["markUnread", "a1", "c0", true])
            findChild(cl, "conversationMenu").close()
            cl.focusList()
            listView().currentIndex = 1
            keyClick(Qt.Key_Menu)
            verify(findChild(cl, "markUnreadItem").text.indexOf("Mark as read") === 0, "a conversation with a count offers Mark as read")
            const sub = findChild(cl, "muteMenu")
            verify(sub, "the Mute… submenu")
            let day = null
            for (let i = 0; i < sub.count; i++)
                if (sub.itemAt(i).objectName === "mute-1d")
                    day = sub.itemAt(i)
            verify(day, "an entry for one day")
            day.triggered()
            compare(Comfort.calls.pop().slice(0, 4), ["muteChat", "a2", "c1", "1d"])
            verify(!findChild(cl, "unmuteItem").visible, "Unmute shows only for a muted conversation")
        }
        // P12: the menu key opened the menu at the mouse pointer, far from the chosen row.
        function test_the_menu_key_opens_the_menu_at_the_chosen_row() {
            App.setConversations(convs(6))
            wait(50)
            cl.focusList()
            const v = listView()
            v.currentIndex = 4
            keyClick(Qt.Key_Menu)
            const menu = findChild(cl, "conversationMenu")
            tryVerify(() => menu.opened)
            const rowTop = v.currentItem.mapToItem(null, 0, 0).y
            const menuTop = menu.contentItem.mapToItem(null, 0, 0).y
            verify(Math.abs(menuTop - rowTop) <= v.currentItem.height * 1.5, menuTop + " far from " + rowTop)
            menu.close()
        }
        function test_unmute_shows_for_a_muted_conversation() {
            Comfort.reset()
            const r = row(0, "a1"); r.muted = true
            App.setConversations([r])
            wait(50)
            cl.focusList()
            listView().currentIndex = 0
            keyClick(Qt.Key_Menu)
            const un = findChild(cl, "unmuteItem")
            verify(un.visible)
            un.triggered()
            compare(Comfort.calls.pop().slice(0, 4), ["muteChat", "a1", "c0", "off"])
        }

        function test_account_badge_only_with_several_accounts() {
            App.init()
            verify(cl.multiAccount, "the demo has four accounts")
        }
    }
}
