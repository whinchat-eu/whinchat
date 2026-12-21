import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Message functions in the pane (mock App and Messaging): what a row shows, what the menu and
// the keys do, replies, editing, deleting with a question, reactions and the files in flight.
Item {
    width: 700; height: 800

    MessageView { id: view; anchors.fill: parent; pane: 0 }

    TestCase {
        name: "Messages"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Theme.scale = 1.0; Theme.compact = false
            Messaging.capsOverride = ({})
            Messaging.calls = []
            Messaging.transfers = []
            App.selectConversation("corp:alpha", "c2")
            wait(80)
        }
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
        function called(prefix) { return Messaging.calls.some(c => c.indexOf(prefix) === 0) }

        function test_rows_show_format_quote_reactions_files_edit_and_deletion() {
            const rich = bubble("rich1")
            verify(rich, "the message is shown")
            compare(rich.reactions.length, 2)
            compare(rich.links[0], "https://example.invalid/notes")
            verify(rich.html.indexOf("<b>Release notes</b>") >= 0)
            const reply = bubble("reply1")
            compare(reply.reply.sender, "Demo Delta")
            const files = bubble("files1")
            compare(files.attachments.length, 2)
            verify(Messaging.thumbs["corp:alpha|c2|files1|a1"], "the preview of the picture was asked for")
            verify(!Messaging.thumbs["corp:alpha|c2|files1|a2"], "a file without a preview is not asked for")
            verify(!called("download"), "nothing is downloaded by showing it")
            verify(bubble("edited1").edited)
            const gone = bubble("gone1")
            verify(gone.deleted)
            verify(!gone.canReply && !gone.canReact && !gone.canEdit, "a deleted message has no actions")
            verify(gone.Accessible.name.indexOf("deleted") >= 0)
            verify(rich.Accessible.name.indexOf("Release notes") >= 0)
            verify(rich.Accessible.name.indexOf("<") < 0, "the name is plain text")
        }
        function test_the_backend_decides_which_functions_exist() {
            verify(bubble("edited1").canEdit && bubble("edited1").canDelete, "own message on a backend with both")
            verify(!bubble("rich1").canEdit, "never a message of someone else")
            Messaging.capsOverride = ({ "corp:alpha": { edit: false, delete: false, replies: false, reactions: false, attachments: false } })
            wait(50)
            const b = bubble("edited1")
            verify(!b.canEdit && !b.canDelete && !b.canReply && !b.canReact && !b.canDownload)
            verify(bubble("rich1").hasMenu, "links keep a menu")
        }
        function test_reply_edit_and_delete_through_the_functions_of_the_pane() {
            view.replyTo(bubble("rich1"))
            const c = view.composerItem
            compare(c.replyInfo.id, "rich1")
            c.input.text = "an answer"
            c.send()
            verify(called("send c2 reply=rich1 an answer"))
            compare(c.replyInfo, null)
            tryVerify(() => bubble("rich1") !== null && view.messageList.count === 8)

            view.editMessage(bubble("edited1"))
            verify(c.editing)
            compare(c.input.text, "This line was changed.")
            c.input.text = "Changed again"
            c.send()
            verify(called("edit edited1 Changed again"))
            tryVerify(() => bubble("edited1").plain === "Changed again")
            verify(!c.editing)

            view.askDelete(bubble("edited1"))
            tryVerify(() => view.deleteConfirm.opened)
            verify(!called("delete"), "nothing is deleted before the question is answered")
            view.deleteConfirm.close()
            wait(50)
            verify(bubble("edited1"), "cancelling keeps the message")
            view.askDelete(bubble("edited1"))
            tryVerify(() => view.deleteConfirm.opened)
            view.deleteConfirm.confirmed()
            tryVerify(() => bubble("edited1") === null)
            verify(called("delete edited1"))
        }
        function test_up_in_an_empty_composer_edits_the_last_own_message() {
            const c = view.composerItem
            c.input.clear()
            c.focusInput()
            keyClick(Qt.Key_Up)
            verify(c.editing)
            compare(c.editId, "edited1")
            compare(c.input.text, "This line was changed.")
            keyClick(Qt.Key_Escape)
            verify(!c.editing)
            compare(c.input.text, "", "Escape restores the empty field")
        }
        function test_up_in_a_field_with_text_or_a_quote_moves_the_cursor_only() {
            const c = view.composerItem
            c.input.text = "line one\nline two"
            c.focusInput()
            keyClick(Qt.Key_Up)
            verify(!c.editing)
            compare(c.input.text, "line one\nline two")
            c.input.clear()
            view.replyTo(bubble("rich1"))
            keyClick(Qt.Key_Up)
            verify(!c.editing, "a pending quote counts as content")
            compare(c.replyInfo.id, "rich1")
            c.cancelBar()
        }
        function test_up_needs_the_edit_capability_and_a_message_young_enough() {
            const c = view.composerItem
            c.input.clear()
            Messaging.capsOverride = ({ "corp:alpha": { edit: false } })
            wait(50)
            c.focusInput()
            keyClick(Qt.Key_Up)
            verify(!c.editing, "the backend takes no edits")
            Messaging.capsOverride = ({ "corp:alpha": { edit: true, editWindowMs: 60000 } })
            wait(50)
            keyClick(Qt.Key_Up)
            verify(!c.editing, "the last own message is older than the limit")
            Messaging.capsOverride = ({ "corp:alpha": { edit: true, editWindowMs: 3 * 3600 * 1000 } })
            wait(50)
            keyClick(Qt.Key_Up)
            verify(c.editing)
            c.cancelBar()
        }
        function test_up_keeps_the_arrow_keys_of_the_mention_list() {
            const c = view.composerItem
            c.input.clear()
            c.focusInput()
            for (const ch of "Hi @Br") keyClick(ch)
            tryVerify(() => c.people.length === 2)
            keyClick(Qt.Key_Down)
            compare(c.mentionIndex, 1)
            keyClick(Qt.Key_Up)
            compare(c.mentionIndex, 0)
            verify(!c.editing)
            keyClick(Qt.Key_Escape)
            c.input.clear()
        }
        function test_quote_puts_the_whole_text_or_the_selection_into_the_field_and_keeps_the_answer() {
            const c = view.composerItem
            c.input.clear()
            view.quoteMessage(bubble("rich1"), "")
            verify(c.input.text.indexOf("> ") === 0, c.input.text)
            verify(c.input.text.indexOf("Release notes") > 0)
            compare(c.replyInfo, null, "a quote is not an answer")
            c.input.clear()
            view.quoteMessage(bubble("rich1"), "two\nlines")
            compare(c.input.text, "> two\n> lines\n")
            c.input.clear()
            view.quoteMessage(bubble("gone1"), "")
            compare(c.input.text, "", "a deleted message cannot be quoted")
        }
        function test_the_menu_offers_quote_and_the_key_q_quotes() {
            const b = bubble("rich1")
            view.openMenu(b, 5, 5)
            const item = findChild(view, "quoteItem")
            verify(item && item.visible)
            item.triggered()
            verify(view.composerItem.input.text.indexOf("> ") === 0)
            view.composerItem.input.clear()
        }
        function test_q_on_the_message_cursor_quotes_that_message() {
            const list = view.messageList
            const c = view.composerItem
            c.input.clear()
            list.forceActiveFocus()
            for (let i = 0; i < list.count && list.cursor < 0; i++)
                list.moveCursor(-1)
            let guard = 0
            while (list.cursorBubble() && list.cursorBubble().msgId !== "rich1" && guard++ < 20)
                list.moveCursor(-1)
            compare(list.cursorBubble().msgId, "rich1")
            keyClick(Qt.Key_Q)
            verify(c.input.text.indexOf("> ") === 0 && c.input.text.indexOf("Release notes") > 0, c.input.text)
            compare(c.replyInfo, null)
            c.input.clear()
        }
        function test_a_link_asks_before_it_opens() {
            const b = bubble("rich1")
            b.linkRequested("https://example.invalid/notes")
            tryVerify(() => view.linkConfirm.opened)
            verify(view.linkConfirm.message.indexOf("https://example.invalid/notes") >= 0, "the real target is shown")
            view.linkConfirm.close()
        }
        function test_reactions_toggle_and_the_picker_follows_the_backend_list() {
            const b = bubble("rich1")
            view.react(b, "\u{1F44D}")
            verify(called("react rich1 \u{1F44D} false"), "the own one is taken back")
            tryVerify(() => bubble("rich1").reactions.some(r => r.emoji === "\u{1F44D}" && r.count === 1 && !r.mine))
            view.react(bubble("rich1"), "\u{1F62E}")
            tryVerify(() => bubble("rich1").reactions.some(r => r.emoji === "\u{1F62E}" && r.mine))
            view.askReaction(bubble("rich1"), bubble("rich1"))
            tryVerify(() => view.reactionPicker.opened)
            compare(view.reactionPicker.allowed.length, 6, "Teams has six reactions")
            compare(view.reactionPicker.shown.length, 6)
            view.reactionPicker.close()
        }
        function test_the_message_cursor_reaches_every_function_by_keyboard() {
            const list = view.messageList
            list.forceActiveFocus()
            keyClick(Qt.Key_Up, Qt.ControlModifier)
            compare(list.cursor, list.count - 1)
            keyClick(Qt.Key_Up, Qt.ControlModifier)
            compare(list.cursor, list.count - 2, "the cursor moves up")
            verify(bubble("edited1").cursor)
            keyClick(Qt.Key_E)
            verify(view.composerItem.editing, "E edits the own message")
            view.composerItem.cancelBar()
            list.forceActiveFocus()
            keyClick(Qt.Key_Up, Qt.ControlModifier)
            keyClick(Qt.Key_Return)
            tryVerify(() => view.actionMenu.opened)
            view.actionMenu.close()
            list.forceActiveFocus()
            keyClick(Qt.Key_Escape)
            compare(list.cursor, -1)
        }
        function test_downloads_and_uploads_show_progress_and_can_be_cancelled() {
            Messaging.downloadAttachment("corp:alpha", "c2", "files1", "a2", "file:///tmp/saved")
            tryVerify(() => view.transferBar.visible)
            verify(bubble("files1").attachmentTransfer("a2", true) !== null)
            const id = Messaging.transfers[0].id
            Messaging.cancelTransfer(id)
            tryVerify(() => !view.transferBar.visible)
            Messaging.begin(true, "corp:alpha", "c2", "", "", "report.txt", 100)
            Messaging.finish(Messaging.transfers[1].id, "failed", "The file could not be read.")
            tryVerify(() => view.transferBar.visible)
            compare(view.transferBar.shown.length, 1)
            Messaging.dismissTransfer(Messaging.transfers[1].id)
            tryVerify(() => !view.transferBar.visible)
        }
        function test_the_pane_of_another_conversation_shows_none_of_the_files() {
            Messaging.begin(false, "corp:alpha", "c1", "x", "y", "other.bin", 10)
            wait(50)
            verify(!view.transferBar.visible)
        }
    }
}
