import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The cache page, the search result list, the offline composer and the jump to a found message.
Item {
    id: top
    width: 700; height: 700
    SettingsCache { id: page; width: 660; height: 680 }
    SearchResults { id: results; x: 0; y: 0; width: 320; height: 400; visible: false }
    Composer { id: offlineComposer; width: 500; offline: true; visible: false }
    MessageView { id: mv; width: 600; height: 400; visible: false }

    TestCase {
        name: "Cache"; when: windowShown
        function init() {
            App.language = "en"
            App.init()
            App.cacheJson = JSON.stringify({ available: true, building: false, indexed: 12,
                retentions: ["off", "1h", "1d", "7d", "30d", "90d", "1y", "forever"],
                accounts: [{ accountId: "corp:alpha", retention: "30d", state: "ok", bytes: 2048, messages: 12 },
                           { accountId: "corp:beta", retention: "off", state: "no-keyring", bytes: 0, messages: 0 }] })
        }
        function findText(item, text) {
            for (const c of item.children) {
                if (c.text === text) return c
                const r = findText(c, text)
                if (r) return r
            }
            return null
        }
        function findList(item) {
            for (const c of item.children) {
                if (c instanceof ListView) return c
                const r = findList(c)
                if (r) return r
            }
            return null
        }
        function msgs(n) {
            const l = []
            for (let i = 0; i < n; i++)
                l.push({ id: "m" + i, sender: "Test User", text: "hello " + i, sentAtMs: Date.now() - (n - i) * 1000,
                         fromMe: false, pending: false, failed: false, externalUnlocked: false })
            return l
        }

        function test_page_shows_sizes_and_the_keyring_hint() {
            verify(findText(page, "Message cache"))
            verify(findText(page, "Clear all caches"))
            verify(findText(page, "No system keyring is available for at least one account. The cache is off for it: nothing is stored and nothing is written unencrypted."))
            verify(findText(page, "No system keyring: the cache is off for this account."))
        }
        function test_key_rotation_is_offered_and_its_state_is_shown() {
            verify(findText(page, "Rotate encryption key"))
            verify(!findText(page, "The encryption key was replaced."))
            const c = Util.parseObject(App.cacheJson)
            c.rotation = "failed"
            App.cacheJson = JSON.stringify(c)
            verify(findText(page, "The key could not be replaced. The old key is still in use. It will be tried again at the next start.").visible)
            c.rotation = "ok"
            App.cacheJson = JSON.stringify(c)
            verify(findText(page, "The encryption key was replaced.").visible)
        }
        function test_page_without_a_cache_says_so() {
            App.cacheJson = JSON.stringify({ available: false, building: false, indexed: 0, retentions: [], accounts: [] })
            verify(findText(page, "The message cache is not available in this session."))
            verify(!findText(page, "Clear all caches").visible)
        }
        function test_retention_choice_reaches_the_core() {
            const b = findText(page, "7 days")
            verify(b)
            mouseClick(b)
            const c = Util.parseObject(App.cacheJson)
            verify(c.accounts.some(a => a.retention === "7d"))
        }
        function test_search_lists_hits_and_opens_one() {
            results.visible = true
            App.setMessages(msgs(3))
            App.history = { "corp:alpha|c1": [{ id: "x1", sender: "Test User", text: "the quick needle here", sentAtMs: Date.now(), fromMe: false }] }
            App.convs = [App.conv("corp:alpha", "c1", "Demo chat", "direct", "", 1, 0, false)]
            let opened = null
            results.opened.connect((a, c, m) => { opened = [a, c, m] })
            results.query = "needle"
            wait(450)
            const view = results.hitView
            compare(view.count, 1)
            compare(results.plain("a &lt;b&gt; <b>c</b>"), "a <b> c")
            view.currentIndex = 0
            view.forceActiveFocus()
            keyClick(Qt.Key_Return)
            compare(opened, ["corp:alpha", "c1", "x1"])
            results.query = ""
            wait(450)
            compare(App.searchJson, "")
            results.visible = false
        }
        function test_the_offline_composer_cannot_send() {
            offlineComposer.visible = true
            verify(!offlineComposer.input.enabled)
            verify(!offlineComposer.usable)
            offlineComposer.offline = false
            verify(offlineComposer.input.enabled)
            offlineComposer.offline = true
            offlineComposer.visible = false
        }
        function test_an_offline_account_shows_the_banner() {
            mv.visible = true
            App.selectConversation("corp:alpha", "c1")
            verify(!mv.offline)
            App.mutate("corp:alpha", { state: "offline" })
            wait(100)
            verify(mv.offline)
            verify(!mv.composerItem.usable)
            App.mutate("corp:alpha", { state: "connected" })
            wait(100)
            verify(!mv.offline)
            mv.visible = false
        }
        function test_the_jump_scrolls_to_the_message_and_marks_it() {
            mv.visible = true
            App.load("en")
            const list = findList(mv)
            App.setMessages(msgs(80))
            App.currentKey = "k1"
            wait(300)
            App.jumpMessage = "m5"
            wait(400)
            compare(App.jumpMessage, "")
            compare(mv.highlightId, "m5")
            verify(!list.follow)
            verify(list.contentY < list.originY + list.contentHeight - list.height - 100, "not at the end")
            wait(2800)
            compare(mv.highlightId, "")
            mv.visible = false
        }
    }
}
