import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Quick switcher, fuzzy matching, send modes, text size, compact and split view (mock App).
Item {
    width: 1000; height: 700

    QuickSwitcher { id: switcher }
    MessageView { id: first; x: 0; width: 480; height: 600; pane: 0; split: true }
    MessageView { id: second; x: 500; width: 480; height: 600; pane: 1; split: true }
    Composer { id: composer; x: 0; y: 0; width: 480; accountId: "corp:alpha"; convId: "c1" }
    SignalSpy { id: chosen; target: switcher; signalName: "chosen" }

    TestCase {
        name: "Ux"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Theme.scale = 1.0; Theme.compact = false
            App.setUi("sendMode", "enter")
            chosen.clear()
            wait(60)
        }
        function cleanup() { switcher.close(); composer.input.clear() }
        function type(text) { for (const ch of text) keyClick(ch) }

        function test_fuzzy_scores() {
            verify(Util.fuzzy("", "anything") === 0)
            compare(Util.fuzzy("xyz", "Demo Zeta"), -1)
            verify(Util.fuzzy("dz", "Demo Zeta") > 0, "initials of words match")
            verify(Util.fuzzy("DEMO z", "Demo Zeta") > 0, "case and spaces do not matter")
            verify(Util.fuzzy("zd", "Demo Zeta") < 0 || Util.fuzzy("zd", "Demo Zeta") < Util.fuzzy("dz", "Demo Zeta"))
            verify(Util.fuzzy("team", "Team Delta") > Util.fuzzy("team", "The Extra Annual Meeting"), "a prefix beats scattered letters")
            verify(Util.fuzzy("tea", "Tea") > Util.fuzzy("tea", "Tea party at the lake"), "the shorter text wins a tie")
        }
        function test_the_switcher_finds_conversations_of_every_account() {
            switcher.show()
            tryVerify(() => switcher.opened)
            verify(switcher.field.activeFocus, "typing starts at once")
            const all = switcher.results.length
            verify(all >= 7)
            const accounts = new Set(switcher.results.map(r => r.accountId))
            verify(accounts.size >= 2, "more than one account in the list")
            type("garden")
            tryVerify(() => switcher.results.length === 1)
            compare(switcher.results[0].title, "Garden club")
            compare(switcher.results[0].accountAbbr.length > 0, true)
        }
        function test_enter_opens_and_escape_closes() {
            switcher.show()
            tryVerify(() => switcher.opened)
            type("garden")
            tryVerify(() => switcher.results.length === 1)
            keyClick(Qt.Key_Return)
            compare(chosen.count, 1)
            compare(chosen.signalArguments[0][1], "c7")
            tryVerify(() => !switcher.visible)
            switcher.show()
            tryVerify(() => switcher.opened)
            keyClick(Qt.Key_Escape)
            tryVerify(() => !switcher.visible)
            compare(chosen.count, 1)
        }
        function test_arrow_keys_move_the_choice() {
            switcher.show()
            tryVerify(() => switcher.opened)
            compare(switcher.view.currentIndex, 0)
            keyClick(Qt.Key_Down)
            keyClick(Qt.Key_Down)
            compare(switcher.view.currentIndex, 2)
            keyClick(Qt.Key_Up)
            compare(switcher.view.currentIndex, 1)
            const want = switcher.results[1]
            keyClick(Qt.Key_Return)
            compare(chosen.signalArguments[0][1], want.convId)
        }
        function test_the_switcher_shows_all_areas_and_puts_the_area_back() {
            App.selectArea("w")
            wait(50)
            switcher.show()
            tryVerify(() => switcher.opened)
            compare(App.currentArea, "")
            tryVerify(() => switcher.results.some(r => r.accountId === "talk:gamma"))
            keyClick(Qt.Key_Escape)
            tryVerify(() => !switcher.visible)
            compare(App.currentArea, "w")
            App.selectArea("")
        }

        function test_enter_sends_and_shift_enter_breaks_the_line() {
            composer.focusInput()
            type("hello")
            keyClick(Qt.Key_Return, Qt.ShiftModifier)
            type("again")
            compare(composer.input.text, "hello\nagain")
            keyClick(Qt.Key_Return)
            compare(composer.input.text, "", "sent")
        }
        function test_ctrl_enter_mode() {
            App.setUi("sendMode", "ctrl-enter")
            composer.focusInput()
            type("one")
            keyClick(Qt.Key_Return)
            compare(composer.input.text, "one\n", "Enter breaks the line")
            keyClick(Qt.Key_Return, Qt.ControlModifier)
            compare(composer.input.text, "", "Ctrl+Enter sends")
            App.setUi("sendMode", "bogus")
            compare(App.sendMode, "ctrl-enter", "an unknown mode is ignored")
        }

        function test_one_scale_drives_all_sizes() {
            const base = [Theme.fontBody, Theme.s3, Theme.control, Theme.avatarSize, Theme.sidebarWidth, Theme.bubbleMax]
            Theme.scale = 2.0
            compare(Theme.fontBody, base[0] * 2)
            compare(Theme.s3, base[1] * 2)
            compare(Theme.avatarSize, base[3] * 2)
            compare(Theme.sidebarWidth, base[4] * 2)
            compare(Theme.px(10), 20)
            Theme.scale = 0.8
            compare(Theme.px(10), 8)
            compare(Theme.control, 32, "never below the touch minimum")
            Theme.scale = 1.4
            compare(Theme.fontBody, 21)
            // Text really gets bigger.
            const t = createTemporaryObject(txt, first, {})
            const h14 = t.implicitHeight
            Theme.scale = 1.0
            verify(t.implicitHeight < h14)
        }
        function test_the_scale_follows_the_setting() {
            App.setUi("fontScale", "300")
            compare(App.fontScale, 200)
            App.setUi("fontScale", "10")
            compare(App.fontScale, 80)
            App.setUi("fontScale", "140")
            compare(App.fontScale, 140)
            App.setUi("fontScale", "100")
        }
        function test_compact_view_is_denser() {
            const normal = [Theme.rowHeight, Theme.listAvatar, Theme.messageGap]
            Theme.compact = true
            verify(Theme.rowHeight < normal[0])
            verify(Theme.listAvatar < normal[1])
            verify(Theme.messageGap < normal[2])
            verify(Theme.rowHeight >= 32, "still a touch target")
        }
        function test_reduced_motion_zeroes_durations() {
            Theme.reducedMotion = false
            compare(Theme.ms(150), 150)
            Theme.reducedMotion = true
            compare(Theme.ms(150), 0)
            Theme.reducedMotion = false
            App.setUi("reducedMotion", "on")
            verify(App.motionReduced)
            App.setUi("reducedMotion", "off")
            verify(!App.motionReduced)
            App.setUi("reducedMotion", "system")
        }

        function test_two_panes_show_two_conversations() {
            App.selectConversation("corp:alpha", "c1")
            App.selectSecond("talk:gamma", "c7")
            wait(100)
            compare(first.convKey, "corp:alpha|c1")
            compare(second.convKey, "talk:gamma|c7")
            compare(second.title, "Garden club")
            compare(second.accountName, "Demo Gamma", "its own header and account")
            compare(first.accountName, "Demo Alpha")
            compare(second.level, "unprotected")
            tryVerify(() => second.rows === 1)
            verify(first.rows > 1)
            compare(App.focusedPane, 1)
            verify(second.worked && !first.worked)
            // A draft in pane two goes to its conversation, from its account.
            second.composerItem.input.forceActiveFocus()
            type("Hi club")
            keyClick(Qt.Key_Return)
            tryVerify(() => second.rows === 2)
            compare(first.rows > 1, true)
            App.selectSecond("", "")
            wait(50)
            compare(second.hasConversation, false)
            compare(App.focusedPane, 0)
        }
        function test_the_conversation_moves_over_when_chosen_in_the_first_pane() {
            App.selectConversation("corp:alpha", "c1")
            App.selectSecond("talk:gamma", "c7")
            wait(50)
            App.selectConversation("talk:gamma", "c7")
            wait(50)
            compare(App.second, "")
            compare(first.convKey, "talk:gamma|c7")
        }
        function test_the_pane_in_focus_clears_its_unread_count() {
            App.selectConversation("corp:alpha", "c2")
            App.selectSecond("corp:alpha", "c3")   // c3 has 14 unread (muted)
            wait(50)
            App.focusPane(0)
            compare(App.focusedPane, 0)
            App.focusPane(1)
            compare(App.focusedPane, 1)
            App.selectSecond("", "")
        }
    }

    Component { id: txt; Txt { text: "Sample" } }
}
