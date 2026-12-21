import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Matrix spaces (switcher, rooms to join, invitation) and single sign-on in the sign-in form.
Item {
    id: scene
    width: 700; height: 900
    SignInChoose { id: choose; width: 480; z: 5 }
    SpaceBar { id: bar; width: 300; z: 10 }
    SpaceRoomsDialog { id: dlg }
    SignInView { id: view; width: 600; height: 800 }
    SignalSpy { id: ssoPicked; target: choose; signalName: "ssoPicked" }
    SignalSpy { id: roomsRequested; target: bar; signalName: "roomsRequested" }

    readonly property var demoSpaces: [
        { key: "m:a|!top", account: "m:a", accountName: "Demo", id: "!top", name: "Demo Top", depth: 0, invited: false, rooms: 2, unread: 3, selected: false },
        { key: "m:a|!sub", account: "m:a", accountName: "Demo", id: "!sub", name: "Demo Sub", depth: 1, invited: false, rooms: 1, unread: 0, selected: false },
        { key: "m:a|!inv", account: "m:a", accountName: "Demo", id: "!inv", name: "Demo Invite", depth: 0, invited: true, rooms: 0, unread: 0, selected: false }
    ]

    TestCase {
        name: "SpacesSso"; when: windowShown
        function init() {
            App.language = "en"; App.init(); App.cancelSignIn()
            App.spaceCalls = []
            App.spacesEmit({ available: false })
            App.ssoEmit("idle")
            ssoPicked.clear(); roomsRequested.clear()
            dlg.close()
            choose.reset()
            wait(30)
        }
        function cleanup() { dlg.close() }
        function findIn(item, pred) {
            for (const c of Array.from(item.children).concat(item.contentItem ? [item.contentItem] : [])) {
                if (pred(c)) return c
                const r = findIn(c, pred)
                if (r) return r
            }
            return null
        }
        function all(item, pred, out) {
            out = out || []
            const kids = Array.from(item.children)
            // A contentItem is usually a child already: look at it once.
            if (item.contentItem && kids.indexOf(item.contentItem) < 0) kids.push(item.contentItem)
            for (const c of kids) {
                if (pred(c)) out.push(c)
                all(c, pred, out)
            }
            return out
        }
        function buttons(item, text) { return all(item, c => c instanceof AppButton && c.visible && c.text === text) }
        function chips() { return all(bar, c => c.hasOwnProperty("dotAbbr") && c.hasOwnProperty("label") && c.visible) }
        function typeServer() {
            choose.choose("matrix")
            wait(30)
            const form = findIn(choose, c => c.hasOwnProperty("ready") && c.hasOwnProperty("submit"))
            const field = findIn(form, c => c instanceof TextField)
            field.forceActiveFocus()
            field.clear()
            App.spaceCalls = []
            for (const ch of "hs.example.invalid") keyClick(ch)
            keyClick(Qt.Key_Return)
            return form
        }

        // ---- single sign-on in the form ----
        function test_the_server_is_looked_up_when_the_address_is_done() {
            typeServer()
            compare(App.spaceCalls.join("|"), "discover matrix hs.example.invalid")
        }
        function test_no_sso_button_until_the_server_offers_it() {
            const form = typeServer()
            compare(buttons(form, "Sign in with single sign-on").length, 0)
            App.ssoEmit("checking", "hs.example.invalid")
            compare(buttons(form, "Sign in with single sign-on").length, 0)
            App.ssoEmit("none", "hs.example.invalid")
            compare(buttons(form, "Sign in with single sign-on").length, 0)
            App.ssoEmit("failed", "hs.example.invalid")
            compare(buttons(form, "Sign in with single sign-on").length, 0)
            verify(findIn(form, c => c instanceof AppButton && c.text === "Sign in"), "the password form stays")
        }
        function test_a_server_with_sso_shows_one_button_that_lets_the_server_choose() {
            const form = typeServer()
            App.ssoEmit("ready", "hs.example.invalid", [])
            const b = buttons(form, "Sign in with single sign-on")
            compare(b.length, 1)
            mouseClick(b[0])
            compare(ssoPicked.count, 1)
            compare(Array.from(ssoPicked.signalArguments[0]).join("|"), "matrix|hs.example.invalid|")
        }
        function test_providers_get_a_button_each() {
            const form = typeServer()
            App.ssoEmit("ready", "hs.example.invalid", [{ id: "oidc-a", name: "Demo A" }, { id: "oidc-b", name: "Demo B" }])
            compare(buttons(form, "Sign in with single sign-on").length, 0)
            const b = buttons(form, "Continue with Demo B")
            compare(b.length, 1)
            mouseClick(b[0])
            compare(Array.from(ssoPicked.signalArguments[0]).join("|"), "matrix|hs.example.invalid|oidc-b")
            compare(buttons(form, "Continue with Demo A").length, 1)
        }
        function test_an_answer_for_another_address_is_not_shown() {
            const form = typeServer()
            App.ssoEmit("ready", "other.example.invalid", [])
            compare(buttons(form, "Sign in with single sign-on").length, 0)
        }
        function test_other_backends_have_no_sso_part() {
            choose.choose("talk")
            wait(30)
            compare(all(choose, c => c instanceof AppButton && c.visible && c.text.indexOf("single sign-on") >= 0).length, 0)
        }
        function test_the_waiting_page_for_sso_has_no_code_box() {
            App.beginSsoSignIn("matrix", "hs.example.invalid", "")
            compare(App.signInState, "waiting")
            wait(30)
            verify(!findIn(view, c => c instanceof Text && c.visible && c.text === "Device code"), "no code box")
            verify(findIn(view, c => c instanceof Text && c.visible && c.text === "Sign in with the browser"), "the title says browser")
            verify(findIn(view, c => c instanceof Text && c.visible && c.text.indexOf("Open the page below") === 0))
            verify(findIn(view, c => c instanceof AppButton && c.visible && c.text === "Open page"), "the page can be opened by hand")
            verify(!findIn(view, c => c instanceof AppButton && c.visible && c.text.indexOf("Trouble with the code") === 0))
        }

        // ---- the space switcher ----
        function test_no_switcher_without_spaces() {
            verify(!bar.visible)
            App.spacesEmit({ available: false })
            verify(!bar.visible)
        }
        function test_chips_for_all_and_every_space() {
            App.spacesEmit({ spaces: demoSpaces })
            wait(30)
            verify(bar.visible)
            compare(chips().map(c => c.label).join("|"), "All conversations|Demo Top (3)|\u203a Demo Sub|Demo Invite (invitation)")
            verify(chips()[0].on, "everything is chosen")
        }
        function test_a_chip_filters_and_the_chosen_one_clears_again() {
            App.spacesEmit({ spaces: demoSpaces })
            wait(30)
            mouseClick(chips()[1])
            compare(App.spaceCalls.join("|"), "select m:a !top")
            const chosen = JSON.parse(JSON.stringify(demoSpaces))
            chosen[0].selected = true
            App.spacesEmit({ current: "m:a|!top", spaces: chosen })
            wait(30)
            verify(chips()[1].on)
            verify(!chips()[0].on)
            mouseClick(chips()[1])
            compare(App.spaceCalls.slice(-1)[0], "select  ")
            mouseClick(chips()[0])
            compare(App.spaceCalls.slice(-1)[0], "select  ")
        }
        function test_the_rooms_button_only_with_a_chosen_space() {
            App.spacesEmit({ spaces: demoSpaces })
            wait(30)
            compare(buttons(bar, "Rooms to join").length, 0)
            const chosen = JSON.parse(JSON.stringify(demoSpaces))
            chosen[1].selected = true
            App.spacesEmit({ current: "m:a|!sub", spaces: chosen })
            wait(30)
            const b = buttons(bar, "Rooms to join")
            compare(b.length, 1)
            mouseClick(b[0])
            compare(roomsRequested.count, 1)
            compare(Array.from(roomsRequested.signalArguments[0]).join("|"), "m:a|!sub|Demo Sub|false")
        }
        function test_an_invitation_opens_the_dialog_instead_of_filtering() {
            App.spacesEmit({ spaces: demoSpaces })
            wait(30)
            mouseClick(chips()[3])
            compare(roomsRequested.count, 1)
            compare(Array.from(roomsRequested.signalArguments[0]).join("|"), "m:a|!inv|Demo Invite|true")
            compare(App.spaceCalls.length, 0, "nothing was selected or joined yet")
        }

        // ---- the rooms not joined ----
        function emitRooms(state, items, extra) {
            App.spacesEmit(Object.assign({ spaces: demoSpaces, rooms: Object.assign({ state: state, account: "m:a", space: "!top", items: items, error: "" }, extra || {}) }))
        }
        function test_the_dialog_lists_only_rooms_not_joined_and_joins_on_click() {
            dlg.show("m:a", "!top", "Demo Top", false)
            wait(30)
            compare(App.spaceCalls.join("|"), "rooms m:a !top")
            verify(findIn(dlg.contentItem, c => c instanceof Text && c.visible && c.text === "Loading the rooms\u2026"))
            emitRooms("ready", [
                { id: "!a", name: "Demo Joined", topic: "", space: false, members: 4, suggested: false, joined: true, joining: false },
                { id: "!b", name: "Demo New", topic: "A topic", space: false, members: 7, suggested: true, joined: false, joining: false },
                { id: "!c", name: "Demo Nested", topic: "", space: true, members: 1, suggested: false, joined: false, joining: true }])
            wait(30)
            verify(!findIn(dlg.contentItem, c => c instanceof Text && c.visible && c.text === "Demo Joined"))
            verify(findIn(dlg.contentItem, c => c instanceof Text && c.visible && c.text === "Demo New"))
            verify(findIn(dlg.contentItem, c => c instanceof Text && c.visible && c.text === "Suggested \u00b7 7 people"), "suggested rooms say so")
            verify(findIn(dlg.contentItem, c => c instanceof Text && c.visible && c.text === "Space \u00b7 1 people"))
            const join = buttons(dlg.contentItem, "Join")
            compare(join.length, 1, "the one that is joining has no join button")
            verify(buttons(dlg.contentItem, "Joining\u2026")[0].enabled === false)
            mouseClick(join[0])
            compare(App.spaceCalls.slice(-1)[0], "join m:a !b")
        }
        function test_the_dialog_says_when_everything_is_joined_or_failed() {
            dlg.show("m:a", "!top", "Demo Top", false)
            emitRooms("ready", [{ id: "!a", name: "Demo Joined", topic: "", space: false, members: 4, suggested: false, joined: true, joining: false }])
            wait(30)
            verify(findIn(dlg.contentItem, c => c instanceof Text && c.visible && c.text === "You have joined every room of this space."))
            emitRooms("failed", [], { error: "Demo error" })
            wait(30)
            verify(findIn(dlg.contentItem, c => c instanceof Text && c.visible && c.text === "The rooms could not be loaded."))
            verify(findIn(dlg.contentItem, c => c instanceof Text && c.visible && c.text === "Demo error"))
        }
        function test_an_answer_for_another_space_is_not_shown() {
            dlg.show("m:a", "!sub", "Demo Sub", false)
            emitRooms("ready", [{ id: "!b", name: "Demo New", topic: "", space: false, members: 7, suggested: false, joined: false, joining: false }])
            wait(30)
            verify(!findIn(dlg.contentItem, c => c instanceof Text && c.visible && c.text === "Demo New"))
        }
        function test_an_invitation_is_accepted_by_a_click_and_never_before() {
            dlg.show("m:a", "!inv", "Demo Invite", true)
            wait(30)
            compare(App.spaceCalls.length, 0, "no rooms are asked for, nothing joined")
            const b = buttons(dlg.contentItem, "Join the space")
            compare(b.length, 1)
            mouseClick(b[0])
            compare(App.spaceCalls[0], "join m:a !inv")
            tryVerify(() => !dlg.opened)
        }
        function test_closing_the_dialog_closes_the_list() {
            dlg.show("m:a", "!top", "Demo Top", false)
            dlg.close()
            tryVerify(() => App.spaceCalls.indexOf("rooms-close") >= 0)
        }
    }
}
