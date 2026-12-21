import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Accessible names and roles, touch target sizes, tab order and focus traps.
Item {
    width: 1000; height: 700

    Rail { id: rail; x: 0; width: 84; height: 700 }
    Sidebar { id: sidebar; x: 90; width: 340; height: 700 }
    MessageView { id: view; x: 440; width: 540; height: 700; pane: 0 }
    SettingsGeneral { id: general; x: 0; y: 0; width: 700; height: 600 }
    SettingsAppearance { id: appearance; x: 0; y: 0; width: 700; height: 600 }
    Item {
        id: field
        // An opener for the dialog test.
        Button { id: opener; text: "open" }
        AppDialog {
            id: dialog
            title: "Dialog"
            AppButton { id: b1; text: "One" }
            AppButton { id: b2; text: "Two" }
        }
    }

    TestCase {
        name: "A11y"; when: windowShown
        function init() { App.language = "en"; App.init(); Theme.scale = 1.0; wait(80) }
        function cleanup() { dialog.close(); Theme.scale = 1.0 }

        // Every item that can take the focus.
        function focusables(root) {
            const out = []
            const walk = it => {
                if (it.visible && it.width > 0 && (it.activeFocusOnTab === true || it instanceof AbstractButton
                    || it instanceof TextField || it instanceof TextArea || it instanceof Slider))
                    out.push(it)
                for (const c of it.children) walk(c)
            }
            walk(root)
            return out
        }
        function nameOf(it) {
            return it.Accessible.name || it.text || it.placeholderText || ""
        }

        function test_every_control_has_a_name() {
            App.selectConversation("corp:alpha", "c1")
            wait(150)
            for (const root of [rail, sidebar, view, general, appearance]) {
                const items = focusables(root)
                verify(items.length > 2)
                for (const it of items)
                    verify(String(nameOf(it)) !== "", String(it) + " in " + root + " has no accessible name")
            }
        }
        function test_the_names_say_what_the_symbols_show() {
            const icon = createTemporaryObject(secIcon, field, { level: "e2e" })
            compare(icon.Accessible.name, App.tr("level-e2e", 0))
            verify(icon.Accessible.description.length > 0)
            compare(icon.Accessible.role, Accessible.Button)
            const quiet = createTemporaryObject(secIcon, field, { level: "quantum", interactive: false })
            compare(quiet.Accessible.role, Accessible.StaticText, "not a button when it does nothing")
            const dot = createTemporaryObject(dotComp, field, { label: "Demo Alpha", abbr: "DA" })
            verify(dot.Accessible.name.indexOf("Demo Alpha") >= 0 && dot.Accessible.name.indexOf("DA") >= 0)
        }
        function test_a_message_is_read_with_sender_time_text_and_state() {
            const m = createTemporaryObject(bubble, field, { sender: "Demo Zeta", text: "Hello there", sentAtMs: Date.now(),
                fromMe: false, pending: false, failed: true, externalUnlocked: false, model: ({}) })
            const n = m.Accessible.name
            verify(n.indexOf("Demo Zeta") === 0, n)
            verify(n.indexOf("Hello there") > 0 && n.indexOf(App.tr("message-failed", 0)) > 0, n)
            verify(n.indexOf(Util.clockTime(m.sentAtMs)) > 0, n)
            const mine = createTemporaryObject(bubble, field, { sender: "Demo Alpha", text: "Mine", sentAtMs: Date.now(),
                fromMe: true, pending: true, failed: false, externalUnlocked: false, model: ({}) })
            verify(mine.Accessible.name.indexOf(App.tr("message-from-me", 0)) === 0)
            verify(mine.Accessible.name.indexOf(App.tr("message-pending", 0)) > 0)
        }
        function test_list_rows_carry_account_level_and_unread() {
            const lv = sidebar.conversationList.children.find(c => c instanceof ListView)
            wait(100)
            const it = lv.itemAtIndex(0)
            verify(it)
            compare(it.Accessible.role, Accessible.ListItem)
            verify(it.Accessible.name.indexOf(it.title) === 0)
            verify(it.Accessible.name.indexOf(it.accountName) > 0, "the account label, not only its colour")
            const unreadRow = (() => { for (let i = 0; i < lv.count; i++) { const r = lv.itemAtIndex(i); if (r && r.unread > 0) return r } return null })()
            verify(unreadRow)
            verify(unreadRow.Accessible.name.indexOf("unread") > 0)
        }
        function test_touch_targets_are_at_least_32_px_at_every_size() {
            for (const scale of [0.8, 1.0, 2.0]) {
                Theme.scale = scale
                wait(30)
                for (const root of [rail, sidebar, view]) {
                    for (const it of focusables(root)) {
                        if (it instanceof AbstractButton && it.visible && it.focusPolicy !== Qt.NoFocus) {
                            verify(it.height >= 32 - 0.5, "height " + it.height + " of " + nameOf(it) + " at " + scale)
                            verify(it.width >= 32 - 0.5, "width " + it.width + " of " + nameOf(it) + " at " + scale)
                        }
                    }
                }
            }
        }
        function test_tab_visits_the_sidebar_in_order_and_never_gets_stuck() {
            const seen = []
            sidebar.forceActiveFocus()
            // Start at the first control: the presence menu.
            const first = focusables(sidebar)[0]
            first.forceActiveFocus()
            for (let i = 0; i < 12; i++) {
                const f = Window.activeFocusItem
                seen.push(f)
                keyClick(Qt.Key_Tab)
                verify(Window.activeFocusItem !== f, "Tab moved on from " + f)
            }
            verify(new Set(seen).size >= 4, "several distinct stops")
            // Shift+Tab goes back to where it came from.
            const at = Window.activeFocusItem
            keyClick(Qt.Key_Tab)
            keyClick(Qt.Key_Backtab)
            compare(Window.activeFocusItem, at)
        }
        function test_a_dialog_keeps_the_focus_inside_and_gives_it_back() {
            opener.forceActiveFocus()
            verify(opener.activeFocus)
            dialog.open()
            tryVerify(() => dialog.opened)
            for (let i = 0; i < 8; i++) {
                keyClick(Qt.Key_Tab)
                const f = Window.activeFocusItem
                let inside = false
                for (let p = f; p; p = p.parent)
                    if (p === dialog.contentItem || p === dialog.contentItem.parent) inside = true
                verify(inside, "focus left the dialog at step " + i + ": " + f)
            }
            keyClick(Qt.Key_Escape)
            tryVerify(() => !dialog.visible)
            tryVerify(() => opener.activeFocus, 1000, "focus comes back to the opener")
        }
        function test_the_list_and_the_message_history_can_be_focused_for_the_keyboard() {
            compare(view.messageList.activeFocusOnTab, true)
            const lv = sidebar.conversationList.children.find(c => c instanceof ListView)
            compare(lv.activeFocusOnTab, true)
        }
    }

    Component { id: secIcon; SecurityIcon {} }
    Component { id: dotComp; AccountDot {} }
    Component { id: bubble; MessageBubble { width: 400 } }
}
