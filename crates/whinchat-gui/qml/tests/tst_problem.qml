import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The shared problem component (what happened, what to do, details folded away) and the places
// that use it: the error bar, the connection banner and the process section.
Item {
    id: top
    width: 700; height: 700
    Column {
        width: parent.width
        ProblemNotice { id: notice; width: parent.width; title: "T"; message: "Something failed."; next: "Do this."; detail: "error=network; version=1" }
        ErrorBar { id: bar; width: parent.width }
        ConnectionBanner { id: banner; width: parent.width }
        ProcessSection { id: section; width: parent.width; model: ({ accountId: "a1", label: "Demo Alpha", processState: "failed",
            processText: "It keeps stopping.", processTip: "", processRestarts: 3, sandboxSummary: "" }) }
    }
    SignalSpy { id: dismissed; target: notice; signalName: "dismissed" }

    TestCase {
        name: "Problem"; when: windowShown
        function init() {
            App.load("en"); App.init()
            App.errorText = ""; App.errorInfo = ""; App.connection = "connected"
            notice.expanded = false
            dismissed.clear()
        }
        function named(root, name) {
            let found = null
            const walk = item => {
                if (item.objectName === name && !found) found = item
                for (const c of item.children) walk(c)
            }
            walk(root)
            return found
        }
        function visibleNamed(root, name) { const i = named(root, name); return i !== null && i.visible }

        function test_the_reason_the_next_step_and_the_title_show_and_the_details_are_folded() {
            compare(named(notice, "problemTitle").text, "T")
            compare(named(notice, "problemMessage").text, "Something failed.")
            compare(named(notice, "problemNext").text, "Do this.")
            verify(!visibleNamed(notice, "problemDetail"), "folded")
            const b = named(notice, "problemDetailsButton")
            verify(b.visible)
            compare(b.text, "Details")
            b.clicked()
            verify(visibleNamed(notice, "problemDetail"))
            compare(named(notice, "problemDetail").text, "error=network; version=1")
            compare(b.text, "Hide details")
            b.clicked()
            verify(!visibleNamed(notice, "problemDetail"))
        }
        function test_the_accessible_text_is_the_plain_words_and_never_the_details_while_folded() {
            compare(notice.Accessible.role, Accessible.AlertMessage)
            compare(notice.Accessible.name, "T Something failed. Do this.")
            compare(notice.Accessible.description, "")
            notice.expanded = true
            compare(notice.Accessible.description, "error=network; version=1")
            verify(named(notice, "problemDetailsButton").Accessible.description.length > 0)
            verify(named(notice, "problemDismiss").Accessible.name.length > 0)
        }
        function test_without_details_title_and_next_step_the_parts_are_left_out() {
            notice.detail = ""; notice.title = ""; notice.next = ""
            verify(!visibleNamed(notice, "problemDetailsButton"))
            verify(!visibleNamed(notice, "problemTitle"))
            verify(!visibleNamed(notice, "problemNext"))
            notice.detail = "d"; notice.title = "T"; notice.next = "Do this."
        }
        function test_the_buttons_are_reached_with_tab_and_work_with_the_keyboard() {
            const b = named(notice, "problemDetailsButton")
            verify(b.focusPolicy === Qt.StrongFocus)
            b.forceActiveFocus()
            keyClick(Qt.Key_Return)
            verify(notice.expanded)
            keyClick(Qt.Key_Return)
            verify(!notice.expanded)
            verify(named(notice, "problemDismiss").focusPolicy === Qt.StrongFocus)
        }
        function test_dismiss_is_signalled() {
            named(notice, "problemDismiss").clicked()
            compare(dismissed.count, 1)
        }
        function test_the_error_bar_shows_the_core_texts_and_dismisses() {
            verify(!bar.visible)
            App.errorText = "The service could not be reached. Check your connection."
            App.errorInfo = JSON.stringify({ title: "Your message was not sent.", next: "Check your internet connection and try again.", detail: "error=network; during=send; version=0.1.0" })
            verify(bar.visible)
            compare(named(bar, "problemTitle").text, "Your message was not sent.")
            compare(named(bar, "problemMessage").text, App.errorText)
            compare(named(bar, "problemNext").text, "Check your internet connection and try again.")
            named(bar, "problemDetailsButton").clicked()
            compare(named(bar, "problemDetail").text, "error=network; during=send; version=0.1.0")
            // A new error starts folded again.
            App.errorText = "Another."
            verify(!visibleNamed(bar, "problemDetail"))
            named(bar, "problemDismiss").clicked()
            compare(App.errorText, "")
            compare(App.errorInfo, "")
            verify(!bar.visible)
        }
        function test_an_error_without_info_still_shows_the_reason() {
            App.errorText = "This is not supported."
            verify(bar.visible)
            verify(!visibleNamed(bar, "problemNext") && !visibleNamed(bar, "problemDetailsButton"))
            compare(bar.Accessible.name, "This is not supported.")
        }
        function test_the_connection_banner_says_what_to_do_and_names_the_state() {
            verify(!banner.visible)
            App.connection = "offline"
            verify(banner.visible)
            compare(named(banner, "problemMessage").text, "You are offline.")
            compare(named(banner, "problemNext").text, "Check your network. Whinchat connects again by itself.")
            named(banner, "problemDetailsButton").clicked()
            compare(named(banner, "problemDetail").text, "connection=offline")
            verify(!visibleNamed(banner, "problemDismiss"), "it goes away when the connection is back")
            App.connection = "reconnecting"
            compare(named(banner, "problemMessage").text, "Reconnecting…")
            App.connection = "connected"
            verify(!banner.visible)
        }
        function test_a_stopped_background_program_gets_a_next_step_and_a_restart_button() {
            const p = named(section, "processProblem")
            verify(p.visible)
            compare(p.tone, "danger")
            compare(named(p, "problemMessage").text, "It keeps stopping.")
            verify(named(p, "problemNext").text.indexOf("Restart") >= 0)
            named(p, "problemDetailsButton").clicked()
            compare(named(p, "problemDetail").text, "process=failed; restarts=3")
        }
    }
}
