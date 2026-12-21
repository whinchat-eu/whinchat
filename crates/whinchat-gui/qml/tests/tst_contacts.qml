import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The unified contacts: nothing is merged by itself, a merge is a call the person causes (a
// suggestion that is accepted, or "Join with ..."), an unmerge gives the accounts back, a
// dismissed suggestion is gone.
Item {
    width: 1100; height: 900
    ContactsDialog { id: dlg }
    SearchResults { id: found; width: 300; height: 300; visible: false }
    SignalSpy { id: contactSpy; target: found; signalName: "contactRequested" }
    SignalSpy { id: spy; target: dlg; signalName: "conversationRequested" }

    TestCase {
        name: "Contacts"; when: windowShown

        function init() {
            App.language = "en"
            App.init()
            Contacts.calls = []
            Contacts.dismissedPairs = []
            Contacts.status = "stored"
            Contacts.entries = [
                { id: "i:corp:alpha|u1", name: "Alex Example", notes: "", avatar: "", saved: false, idents: [
                    { account: "corp:alpha", person: "u1", name: "Alex Example", accountLabel: "Alpha", accountColor: "#2d6cdf", accountAbbr: "AL", detail: "", live: true, convs: [{ id: "c1", title: "Alex Example" }] } ] },
                { id: "i:matrix:beta|@alex", name: "alex example", notes: "", avatar: "", saved: false, idents: [
                    { account: "matrix:beta", person: "@alex", name: "alex example", accountLabel: "Beta", accountColor: "#1f9d6b", accountAbbr: "BE", detail: "", live: true, convs: [] } ] },
                { id: "i:corp:alpha|u2", name: "Robin Sample", notes: "", avatar: "", saved: false, idents: [
                    { account: "corp:alpha", person: "u2", name: "Robin Sample", accountLabel: "Alpha", accountColor: "#2d6cdf", accountAbbr: "AL", detail: "", live: true, convs: [] } ] }
            ]
            Contacts.suggestionList = [{ a: "i:corp:alpha|u1", b: "i:matrix:beta|@alex", why: "same-name" }]
            Focus.alarm = ({ version: 1, enabled: false, sound: true, contacts: [], senders: [], keywords: [] })
        }
        function cleanup() { dlg.close(); dlg.picking = false; dlg.selectedId = ""; dlg.selectedKey = ""; dlg.tab = "people" }

        function all(root, pred) {
            const out = []
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                if (pred(it)) out.push(it)
                for (const c of (it.children || [])) walk(c)
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return out
        }
        function button(text) {
            const l = all(dlg, it => it instanceof AppButton && it.visible && it.text === text)
            return l.length > 0 ? l[0] : null
        }
        function open() {
            dlg.open()
            tryCompare(dlg, "opened", true)
        }
        function calls(name) { return Contacts.calls.filter(c => c.name === name) }

        function test_lists_people_and_does_not_merge_by_itself() {
            open()
            compare(dlg.shown.length, 3)
            compare(dlg.suggestions.length, 1)
            compare(calls("merge").length, 0)
            verify(calls("activate").length > 0)
            compare(calls("activate")[0].args[0], true)
        }
        function test_search_filters_by_name_and_identity() {
            open()
            dlg.query = "robin"
            compare(dlg.shown.length, 1)
            dlg.query = "ALEX"
            compare(dlg.shown.length, 2)
            dlg.query = ""
        }
        function test_suggestion_merge_is_an_explicit_call() {
            open()
            dlg.tab = "suggestions"
            const join = button("Join")
            verify(join !== null)
            compare(calls("merge").length, 0)
            join.clicked()
            compare(calls("merge").length, 1)
            compare(calls("merge")[0].args[0], "i:corp:alpha|u1")
            compare(calls("merge")[0].args[1], "i:matrix:beta|@alex")
            compare(dlg.shown.length, 2)
            compare(dlg.suggestions.length, 0)
        }
        function test_dismissed_suggestion_goes_and_can_come_back() {
            open()
            dlg.tab = "suggestions"
            const no = button("Not the same person")
            verify(no !== null)
            no.clicked()
            compare(calls("dismiss").length, 1)
            compare(dlg.suggestions.length, 0)
            compare(dlg.data.dismissed, 1)
            const again = button("Show the 1 dismissed suggestions again")
            verify(again !== null)
            again.clicked()
            compare(calls("clearDismissed").length, 1)
        }
        function test_merge_with_picker_and_unmerge_gives_accounts_back() {
            open()
            dlg.select(dlg.entryById("i:corp:alpha|u1"))
            verify(dlg.current !== null)
            const merge = button("Join with …")
            verify(merge !== null)
            merge.clicked()
            verify(dlg.picking)
            // Clicking the other person merges the two.
            Contacts.merge(dlg.current.id, "i:matrix:beta|@alex")
            dlg.picking = false
            compare(dlg.shown.length, 2)
            const merged = dlg.entries.find(e => e.merged)
            verify(merged !== undefined)
            compare(merged.idents.length, 2)
            dlg.select(merged)
            const sep = all(dlg, it => it instanceof AppButton && it.visible && it.text === "Separate")
            compare(sep.length, 2)
            sep[1].clicked()
            compare(calls("unmerge").length, 1)
            compare(dlg.entries.length, 3)
            verify(dlg.entries.every(e => e.idents.length === 1))
        }
        function test_open_for_sender_selects_the_contact() {
            dlg.openFor("matrix:beta", "alex example", "")
            tryCompare(dlg, "opened", true)
            verify(dlg.current !== null)
            compare(dlg.current.id, "i:matrix:beta|@alex")
        }
        function test_open_conversation_button_emits_signal() {
            open()
            dlg.select(dlg.entryById("i:corp:alpha|u1"))
            spy.clear()
            const b = button("Open Alex Example")
            verify(b !== null)
            b.clicked()
            compare(spy.count, 1)
            compare(spy.signalArguments[0][0], "corp:alpha")
            compare(spy.signalArguments[0][1], "c1")
        }
        function test_search_shows_matching_contacts_and_opens_their_card() {
            found.query = "ab"
            compare(found.people.length, 0)
            found.query = "robin"
            compare(found.people.length, 1)
            compare(found.people[0].name, "Robin Sample")
            contactSpy.clear()
            const chips = all(found, it => it.Accessible.name === "Show contact: Robin Sample")
            verify(chips.length > 0)
            chips[0].open()
            compare(contactSpy.count, 1)
            compare(contactSpy.signalArguments[0][0], "corp:alpha")
            found.query = ""
        }
        function test_memory_status_is_said() {
            Contacts.status = "memory"
            open()
            verify(all(dlg, it => it.text !== undefined && String(it.text).indexOf("kept in memory only") >= 0).length > 0)
        }
    }
}
