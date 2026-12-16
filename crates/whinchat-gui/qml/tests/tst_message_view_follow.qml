import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    id: top
    width: 600; height: 400
    MessageView { id: mv; anchors.fill: parent }

    TestCase {
        name: "Follow"
        when: windowShown
        function msgs(n) {
            const l = []
            for (let i = 0; i < n; i++)
                l.push({ id: "m" + i, sender: "Test User", text: "hello " + i, sentAtMs: Date.now() - (n - i) * 1000, fromMe: i % 3 === 0, pending: false, failed: false })
            return l
        }
        function findList(item) {
            for (let i = 0; i < item.children.length; i++) {
                const c = item.children[i]
                if (c instanceof ListView) return c
                const r = findList(c)
                if (r) return r
            }
            return null
        }
        function lastVisible(l) { return l.contentY + l.height >= l.originY + l.contentHeight - 1 }
        function log(l, what) { console.log(what, "y", l.contentY, "end", l.originY + l.contentHeight - l.height, "follow", l.follow, "atYEnd", l.atYEnd, "lastVisible", lastVisible(l)) }
        function test_follow() {
            App.load("en")
            const list = findList(mv)
            App.messagesJson = "[]"
            App.currentConversation = "c1"
            wait(100)
            App.messagesJson = JSON.stringify(msgs(60))
            wait(300); log(list, "open")
            verify(lastVisible(list), "open")
            App.messagesJson = JSON.stringify(msgs(61))
            wait(300); log(list, "append")
            verify(lastVisible(list), "append")
            const l = msgs(62); l[61].pending = true
            App.messagesJson = JSON.stringify(l)
            wait(300); log(list, "append pending")
            l[61].pending = false
            App.messagesJson = JSON.stringify(l)
            wait(300); log(list, "settle")
            verify(lastVisible(list), "settle")
            top.height = 336
            wait(200); log(list, "shrink")
            verify(list.atYEnd && list.follow, "stays at end when the view shrinks")
            top.height = 400
            wait(200)
            // user scrolls up with the wheel
            mouseWheel(list, 100, 100, 0, 480)
            wait(500); log(list, "wheel up")
            const y = list.contentY
            verify(!list.follow, "wheel stops follow")
            App.messagesJson = JSON.stringify(msgs(63))
            wait(300); log(list, "append while up")
            verify(Math.abs(list.contentY - y) < 2, "keeps position")
            list.contentY = list.originY + 500
            wait(300); log(list, "middle"); const y2 = list.contentY
            App.messagesJson = JSON.stringify(msgs(63).map(m => Object.assign(m, {text: m.text + "!"})))
            wait(300); log(list, "replace in middle")
            verify(Math.abs(list.contentY - y2) < 2, "keeps middle")
            list.contentY = list.originY + list.contentHeight - list.height + list.bottomMargin
            wait(500); log(list, "wheel to end")
            verify(list.follow, "follow again at end")
            App.messagesJson = JSON.stringify(msgs(64))
            wait(300); log(list, "append at end")
            verify(list.atYEnd && list.follow, "follows")
            App.messagesJson = JSON.stringify(msgs(2))
            App.currentConversation = "c2"
            wait(300); log(list, "other conv short"); console.log("short", list.originY, list.contentHeight, list.height, list.contentY); verify(list.contentY <= list.originY && list.atYEnd, "short list shows its top")
            App.messagesJson = JSON.stringify(msgs(80))
            App.currentConversation = "c3"
            wait(300); log(list, "other conv long")
            verify(list.atYEnd && list.follow, "new conv at end")
        }
    }
}
