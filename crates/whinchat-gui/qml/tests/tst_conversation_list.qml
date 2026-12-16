import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 300; height: 400
    ConversationList { id: cl; anchors.fill: parent; property string last: ""; onChosen: id => last = id }

    TestCase {
        name: "Convs"; when: windowShown
        function convs(n, first) {
            const l = []
            for (let i = 0; i < n; i++)
                l.push({ id: "c" + i, backend: "demo", title: "Conv " + i, kind: "direct", preview: "p" + i, lastActivityMs: Date.now() - i * 60000, unread: 0, muted: false })
            if (first !== undefined) l.unshift(l.splice(first, 1)[0])
            return l
        }
        function view() { return cl.children[0] }
        function test_scroll_and_keys() {
            App.load("en")
            App.conversationsJson = JSON.stringify(convs(40))
            wait(100)
            const v = cl.children.find(c => c instanceof ListView)
            v.contentY = 500
            wait(100)
            App.conversationsJson = JSON.stringify(convs(40, 7))   // c7 got a message and moved up
            wait(100)
            compare(v.contentY, 500, "scroll kept")
            compare(v.model.get(0).id, "c7")
            App.currentConversation = "c3"
            wait(50)
            compare(v.currentIndex, 4)
            App.conversationsJson = JSON.stringify(convs(40, 3))
            wait(50)
            compare(v.currentIndex, 0, "follows the selected one")
            cl.focusList()
            keyClick(Qt.Key_Down)
            keyClick(Qt.Key_Return)
            compare(cl.last, "c0")
            cl.filter = "conv 1"
            wait(50)
            compare(v.count, 11)
            compare(v.model.get(0).title, "Conv 1")
            cl.filter = ""
            wait(50)
            compare(v.count, 40)
            App.conversationsJson = "[]"
            wait(50)
            compare(v.count, 0)
        }
    }
}
