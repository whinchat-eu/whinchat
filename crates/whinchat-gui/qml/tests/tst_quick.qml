import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Quick access: reply later, bookmarks, text snippets and the command palette (mock App and Quick).
Item {
    width: 1000; height: 700

    ReplyLaterEditor { id: laterEditor }
    ReplyLaterView { id: laterView }
    ReplyLaterBar { id: laterBar; width: 600; accountId: "corp:alpha"; convId: "c1"; title: "Chat" }
    BookmarkEditor { id: bookmarkEditor }
    BookmarksView { id: bookmarksView }
    SnippetPicker { id: picker }
    SnippetsSettings { id: snippetsPage; width: 600; height: 500 }
    QuickSwitcher { id: switcher }
    SignalSpy { id: picked; target: picker; signalName: "chosen" }
    SignalSpy { id: opened; target: laterView; signalName: "openRequested" }

    TestCase {
        name: "Quick"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            snippetsPage.width = 600
            Quick.later = []; Quick.bookmarkList = []; Quick.snippetList = []; Quick.calls = []
            Quick.ran = []; Quick.commandList = []; Quick.resultJson = ""; Quick.touch()
            picked.clear(); opened.clear()
            wait(30)
        }
        function cleanup() {
            laterEditor.close(); laterView.close(); bookmarkEditor.close(); bookmarksView.close()
            picker.close(); switcher.close()
        }
        function type(text) { for (const ch of text) keyClick(ch) }
        function lastCall(op) {
            const c = Quick.calls.filter(x => x.op === op)
            return c.length ? c[c.length - 1] : null
        }

        // ---- reply later ----

        // P12: in a narrow settings pane in German the row of snippet buttons was wider than the
        // pane and pushed the whole page, its texts included, past the right edge.
        function test_a_narrow_snippets_page_keeps_everything_inside() {
            App.language = "de"; App.init()
            snippetsPage.width = 340
            wait(50)
            const walk = it => {
                for (const c of it.children) {
                    if (!c.visible || c.width <= 0) continue
                    const right = c.mapToItem(snippetsPage, c.width, 0).x
                    verify(right <= snippetsPage.width + 1, String(c) + " " + (c.text || "") + ": " + right + " > " + snippetsPage.width)
                    walk(c)
                }
            }
            walk(snippetsPage)
            snippetsPage.width = 600
        }
        function test_a_preset_marks_the_conversation_with_a_reminder() {
            laterEditor.startMark("corp:alpha", "c1", "m3", "Chat")
            tryVerify(() => laterEditor.opened)
            laterEditor.pick("1h", 0)
            const c = lastCall("laterSet")
            verify(c)
            compare(c.when, "1h")
            compare(c.message, "m3")
            compare(Quick.later.length, 1)
            verify(Quick.later[0].dueMs > Date.now() + 3000000)
            tryVerify(() => !laterEditor.visible)
        }
        function test_no_reminder_is_a_mark_only() {
            laterEditor.startMark("corp:alpha", "c1", "", "Chat")
            laterEditor.pick("none", 0)
            compare(Quick.later.length, 1)
            compare(Quick.later[0].dueMs, 0)
        }
        function test_a_time_of_your_own_is_checked() {
            laterEditor.startMark("corp:alpha", "c1", "", "Chat")
            laterEditor.dateInput.text = "not a date"
            laterEditor.submitCustom()
            compare(laterEditor.error, "format")
            compare(Quick.later.length, 0)
            laterEditor.dateInput.text = "2001-01-01"
            laterEditor.timeInput.text = "10:00"
            laterEditor.submitCustom()
            compare(laterEditor.error, "past")
            compare(Quick.later.length, 0)
            const t = new Date(Date.now() + 2 * 86400000)
            laterEditor.dateInput.text = t.getFullYear() + "-" + (t.getMonth() + 1) + "-" + t.getDate()
            laterEditor.timeInput.text = "07:30"
            laterEditor.submitCustom()
            compare(laterEditor.error, "")
            compare(Quick.later.length, 1)
            compare(new Date(Quick.later[0].dueMs).getHours(), 7)
        }
        function test_snooze_moves_the_reminder_of_an_existing_mark() {
            Quick.laterSet("corp:alpha", "c1", "", "1h", 0)
            const before = Quick.later[0].dueMs
            laterEditor.startSnooze("corp:alpha", "c1", "Chat")
            verify(laterEditor.existing)
            laterEditor.pick("3h", 0)
            compare(lastCall("laterSnooze").when, "3h")
            verify(Quick.later[0].dueMs > before)
        }
        function test_the_list_shows_marks_and_the_bar_follows_the_conversation() {
            verify(!laterBar.visible)
            Quick.laterSet("corp:alpha", "c1", "", "10m", 0)
            tryVerify(() => laterBar.visible)
            laterView.open()
            tryVerify(() => laterView.opened)
            compare(laterView.items.length, 1)
            compare(laterView.list.count, 1)
            Quick.laterDone("corp:alpha", "c1")
            tryVerify(() => !laterBar.visible)
            compare(laterView.items.length, 0)
        }
        // P12: only the rows in sight were built, so Tab skipped the others or put the focus on a
        // button out of sight.
        function test_tab_goes_through_every_row_and_keeps_the_button_in_sight() {
            for (let i = 0; i < 8; i++)
                Quick.laterSet("corp:alpha", "c" + i, "", "1h", 0)
            laterView.open()
            tryVerify(() => laterView.opened)
            const v = laterView.list
            tryVerify(() => v.count === 8 && v.height > 0)
            verify(v.contentHeight > v.height + 1, "the list must scroll for this test")
            // The row of the focused button; it must be in sight.
            const step = (key, i) => {
                keyClick(key)
                const f = Window.activeFocusItem
                let p = f
                while (p && p.modelData === undefined)
                    p = p.parent
                if (!p)
                    return ""
                const y = f.mapToItem(v, 0, 0).y
                verify(y >= -1 && y + f.height <= v.height + 1,
                    "focused button out of sight at step " + i + ": " + y + " in " + v.height)
                return p.modelData.convId
            }
            const seen = []
            for (let i = 0; i < 25; i++) {
                const c = step(Qt.Key_Tab, i)
                if (c !== "" && seen[seen.length - 1] !== c)
                    seen.push(c)
            }
            compare(seen, laterView.items.map(it => it.convId), "every row, in order")
            const back = []
            for (let i = 0; i < 25; i++) {
                const c = step(Qt.Key_Backtab, i)
                if (c !== "" && back[back.length - 1] !== c)
                    back.push(c)
            }
            compare(back.slice(0, 8), seen.slice().reverse(), "Shift+Tab goes back up, row by row")
        }
        function test_a_mark_that_is_due_counts() {
            Quick.laterSet("corp:alpha", "c1", "", "custom", Date.now() + 100)
            wait(150)
            Quick.touch()
            compare(Quick.dueCount, 1)
            verify(laterView.dueText(laterView.items[0]) !== "")
        }

        // ---- bookmarks ----

        function test_a_bookmark_is_a_reference_unless_a_copy_is_asked_for() {
            bookmarkEditor.start("corp:alpha", "c1", "m1", "Chat", "the secret text", "Demo", 5)
            tryVerify(() => bookmarkEditor.opened)
            verify(!bookmarkEditor.copySwitch.value)
            bookmarkEditor.noteInput.text = "check"
            bookmarkEditor.tagInput.text = "work"
            bookmarkEditor.save()
            compare(Quick.bookmarkList.length, 1)
            compare(Quick.bookmarkList[0].copy, null)
            compare(Quick.bookmarkList[0].note, "check")
            // Again, now with a copy, then without.
            bookmarkEditor.start("corp:alpha", "c1", "m1", "Chat", "the secret text", "Demo", 5)
            verify(bookmarkEditor.bookmarkId !== "")
            bookmarkEditor.copySwitch.value = true
            bookmarkEditor.save()
            compare(Quick.bookmarkList.length, 1)
            compare(Quick.bookmarkList[0].copy, "the secret text")
            bookmarkEditor.start("corp:alpha", "c1", "m1", "Chat", "the secret text", "Demo", 5)
            verify(bookmarkEditor.hasCopy)
            bookmarkEditor.copySwitch.value = false
            bookmarkEditor.save()
            compare(Quick.bookmarkList[0].copy, null)
            verify(lastCall("bookmarkDropCopy"))
        }
        function test_a_bookmark_of_a_conversation_has_no_copy() {
            bookmarkEditor.start("corp:alpha", "c1", "", "Chat", "text", "Demo", 5)
            verify(!bookmarkEditor.forMessage)
            bookmarkEditor.save()
            compare(Quick.bookmarkList.length, 1)
            compare(Quick.bookmarkList[0].copy, null)
        }
        function test_the_list_searches_and_filters() {
            Quick.bookmarkSave("corp:alpha", "c1", "m1", "invoice for may", "money", false, "", "", 0)
            Quick.bookmarkSave("corp:beta", "c2", "m2", "garden plan", "home", false, "", "", 0)
            Quick.bookmarkSave("corp:alpha", "c3", "", "", "home", false, "", "", 0)
            bookmarksView.show()
            tryVerify(() => bookmarksView.opened)
            compare(bookmarksView.items.length, 3)
            bookmarksView.tagFilter = "home"
            compare(bookmarksView.items.length, 2)
            bookmarksView.accountFilter = "corp:beta"
            compare(bookmarksView.items.length, 1)
            compare(bookmarksView.items[0].note, "garden plan")
            bookmarksView.tagFilter = ""
            bookmarksView.accountFilter = ""
            bookmarksView.searchInput.text = "invoice"
            compare(bookmarksView.items.length, 1)
            bookmarksView.searchInput.text = "nothing like it"
            compare(bookmarksView.items.length, 0)
        }

        // ---- snippets ----

        function test_the_picker_filters_and_hands_over_the_expanded_text() {
            Quick.snippetSave("", "Greeting", "", "Hello {name}, {date}")
            Quick.snippetSave("", "Thanks", "", "Thank you!")
            picker.show("corp:alpha", "c1")
            tryVerify(() => picker.opened)
            compare(picker.results.length, 2)
            type("gree")
            tryVerify(() => picker.results.length === 1)
            // The text is shown with its placeholders filled in before anything goes in.
            compare(picker.preview, "Hello Name of c1, 2026-12-21")
            compare(findChild(picker.contentItem, "snippetPreview").text, picker.preview)
            compare(picked.count, 0)
            keyClick(Qt.Key_Return)
            compare(picked.count, 1)
            compare(picked.signalArguments[0][0], "Hello Name of c1, 2026-12-21")
            tryVerify(() => !picker.visible)
        }
        function test_the_picker_with_nothing_to_pick_chooses_nothing() {
            picker.show("corp:alpha", "c1")
            tryVerify(() => picker.opened)
            compare(picker.results.length, 0)
            keyClick(Qt.Key_Return)
            compare(picked.count, 0)
        }
        function test_an_abbreviation_comes_first_and_the_preview_is_what_goes_in() {
            Quick.snippetSave("", "Agreement", "", "We agree, {me}")
            Quick.snippetSave("", "Greeting", "g", "Hello {name}")
            Quick.snippetSave("", "Grand", "gr", "Grand at {time}")
            picker.show("corp:alpha", "c1")
            tryVerify(() => picker.opened)
            type("gr")
            tryVerify(() => picker.results.length === 3)
            compare(picker.results.map(r => r.name), ["Grand", "Agreement", "Greeting"])
            picker.field.clear()
            type("/g")
            tryVerify(() => picker.results[0].name === "Greeting")
            compare(picker.results.map(r => r.name), ["Greeting", "Grand", "Agreement"])
            compare(picker.preview, "Hello Name of c1")
            keyClick(Qt.Key_Down)
            compare(picker.preview, "Grand at 09:05")
            keyClick(Qt.Key_Return)
            compare(picked.count, 1)
            compare(picked.signalArguments[0][0], "Grand at 09:05")
        }
        function test_a_click_chooses_and_a_click_on_the_chosen_snippet_inserts() {
            Quick.snippetSave("", "Alpha", "", "first")
            Quick.snippetSave("", "Beta", "b", "second for {name}")
            picker.show("corp:alpha", "c2")
            tryVerify(() => picker.opened)
            // (the popup grows by the preview and centres itself again: wait for the layout)
            tryVerify(() => picker.view.itemAtIndex(1) !== null && picker.view.itemAtIndex(1).width > 100)
            wait(50)
            compare(picker.view.currentIndex, 0)
            mouseClick(picker.view.itemAtIndex(1))
            compare(picked.count, 0)
            compare(picker.view.currentIndex, 1)
            compare(picker.preview, "second for Name of c2")
            verify(picker.visible)
            mouseClick(picker.view.itemAtIndex(1))
            compare(picked.count, 1)
            compare(picked.signalArguments[0][0], "second for Name of c2")
            tryVerify(() => !picker.visible)
        }
        function test_the_settings_page_keeps_an_abbreviation_and_refuses_a_taken_one() {
            snippetsPage.startNew()
            snippetsPage.nameInput.text = "Sig"
            snippetsPage.abbrInput.text = " /sig"
            snippetsPage.textInput.text = "Regards, {me}"
            snippetsPage.save()
            compare(lastCall("snippetSave").abbr, " /sig")
            tryVerify(() => !snippetsPage.editing)
            compare(snippetsPage.snippets[0].abbr, "sig")
            snippetsPage.startEdit(snippetsPage.snippets[0])
            compare(snippetsPage.abbrInput.text, "sig")
            snippetsPage.editing = false
            snippetsPage.startNew()
            snippetsPage.nameInput.text = "Other"
            snippetsPage.abbrInput.text = "SIG"
            snippetsPage.textInput.text = "x"
            snippetsPage.save()
            compare(Quick.snippetList.length, 1)
            verify(snippetsPage.editing)
            compare(JSON.parse(Quick.resultJson).key, "quick-error-abbr-taken")
            snippetsPage.editing = false
        }
        function test_tab_and_shift_tab_leave_the_snippet_text() {
            snippetsPage.startNew()
            snippetsPage.nameInput.text = "Tabbed"
            snippetsPage.textInput.forceActiveFocus()
            type("ab")
            keyClick(Qt.Key_Tab)
            verify(snippetsPage.saveButton.activeFocus, "Tab went to Save, not " + Window.activeFocusItem)
            compare(snippetsPage.textInput.text, "ab")
            snippetsPage.textInput.forceActiveFocus()
            keyClick(Qt.Key_Backtab)
            verify(snippetsPage.abbrInput.activeFocus, "Shift+Tab went to the abbreviation, not " + Window.activeFocusItem)
            compare(snippetsPage.textInput.text, "ab")
            snippetsPage.editing = false
        }
        function test_the_settings_page_adds_edits_and_removes() {
            snippetsPage.startNew()
            snippetsPage.nameInput.text = "Sig"
            snippetsPage.textInput.text = "Regards, {me}"
            snippetsPage.save()
            compare(Quick.snippetList.length, 1)
            tryVerify(() => !snippetsPage.editing)
            compare(snippetsPage.snippets.length, 1)
            snippetsPage.startEdit(snippetsPage.snippets[0])
            snippetsPage.textInput.text = "Best, {me}"
            snippetsPage.save()
            compare(Quick.snippetList[0].text, "Best, {me}")
            // A second one with the same name is refused and the form stays open.
            snippetsPage.startNew()
            snippetsPage.nameInput.text = "sig"
            snippetsPage.textInput.text = "other"
            snippetsPage.save()
            compare(Quick.snippetList.length, 1)
            verify(snippetsPage.editing)
            snippetsPage.editing = false
            Quick.snippetRemove(Quick.snippetList[0].id)
            compare(snippetsPage.snippets.length, 0)
        }

        // ---- palette ----

        function test_commands_follow_the_conversations() {
            Quick.commandList = [{ id: "later.show", title: "Open reply later" }, { id: "settings.privacy", title: "Settings: Privacy" }]
            switcher.show()
            tryVerify(() => switcher.opened)
            type("priv")
            tryVerify(() => switcher.results.some(r => r.type === "cmd"))
            const cmds = switcher.results.filter(r => r.type === "cmd")
            compare(cmds.length, 1)
            compare(cmds[0].id, "settings.privacy")
            const lastConv = switcher.results.map(r => r.type).lastIndexOf("conv")
            verify(lastConv < switcher.results.length - 1, "the command is after the conversations")
        }
        function test_a_command_runs_after_the_switcher_closed() {
            Quick.commandList = [{ id: "later.show", title: "Open reply later" }]
            switcher.show(">")
            tryVerify(() => switcher.opened)
            compare(switcher.mode, "commands")
            compare(switcher.results.length, 1)
            compare(switcher.results[0].type, "cmd")
            keyClick(Qt.Key_Return)
            tryVerify(() => !switcher.visible)
            compare(Quick.ran, ["later.show"])
        }
        function test_escape_runs_nothing() {
            Quick.commandList = [{ id: "later.show", title: "Open reply later" }]
            switcher.show(">")
            tryVerify(() => switcher.opened)
            keyClick(Qt.Key_Escape)
            tryVerify(() => !switcher.visible)
            compare(Quick.ran.length, 0)
        }
        function test_at_lists_direct_chats_only() {
            Quick.commandList = [{ id: "later.show", title: "Open reply later" }]
            switcher.show("@")
            tryVerify(() => switcher.opened)
            compare(switcher.mode, "people")
            verify(switcher.results.length > 0)
            verify(switcher.results.every(r => r.type === "conv" && r.kind === "direct"))
        }
        function test_the_commands_list_is_bounded() {
            const many = []
            for (let i = 0; i < 40; i++)
                many.push({ id: "x." + i, title: "Command " + i })
            Quick.commandList = many
            switcher.show(">")
            tryVerify(() => switcher.opened)
            compare(switcher.results.length, switcher.maxCommands)
        }
    }
}
