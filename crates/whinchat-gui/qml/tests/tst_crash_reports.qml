import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 760; height: 900
    SettingsCrashReports { id: page; width: 720; height: 880 }

    TestCase {
        name: "CrashReports"; when: windowShown
        function find(item, name) {
            for (const c of item.children) {
                if (c.objectName === name) return c
                const r = find(c, name)
                if (r) return r
            }
            return null
        }
        function findAll(item, name, out) {
            out = out || []
            for (const c of item.children) {
                if (c.objectName === name) out.push(c)
                findAll(c, name, out)
            }
            return out
        }
        function init() {
            App.language = "en"
            App.init()
            CrashReports.reset()
            page.reviewDialog.close()
            page.urlError = ""
        }
        function oneReport() {
            CrashReports.reports = [{ id: "crash-1-gui", timeMs: 1700000000000, component: "gui", size: 900 }]
        }

        function test_off_by_default_without_an_address_and_without_reports() {
            compare(CrashReports.keepLocal, false)
            compare(find(page, "keepLocal").checked, false)
            compare(find(page, "uploadUrl").text, "")
            verify(find(page, "listEmpty").visible)
            verify(!find(page, "deleteAll").visible)
            verify(!find(page, "policyNote").visible)
        }
        function test_the_switch_and_the_address_reach_the_core() {
            find(page, "keepLocal").toggle()
            find(page, "keepLocal").toggled()
            compare(CrashReports.keepLocal, true)
            const f = find(page, "uploadUrl")
            f.text = "http://crash.example.invalid/in"
            f.editingFinished()
            compare(page.urlError, "https")
            verify(find(page, "uploadError").visible)
            f.text = "https://crash.example.invalid/in"
            f.editingFinished()
            compare(page.urlError, "")
            compare(CrashReports.uploadUrl, "https://crash.example.invalid/in")
            verify(!find(page, "uploadError").visible)
        }
        function test_a_policy_blocks_the_page() {
            CrashReports.allowed = false
            verify(find(page, "policyNote").visible)
            compare(find(page, "keepLocal").enabled, false)
            compare(find(page, "uploadUrl").enabled, false)
        }
        function test_a_report_is_listed_and_review_does_not_send() {
            oneReport()
            compare(findAll(page, "reportRow").length, 1)
            find(page, "reportReview").clicked()
            verify(page.reviewDialog.opened)
            compare(CrashReports.sent.length, 0)
            // Every field shows its real value; the fixed ones cannot be unticked.
            verify(find(page.reviewDialog.contentItem, "reviewFieldBox-component") !== null)
            compare(find(page.reviewDialog.contentItem, "reviewFieldBox-component").enabled, false)
            compare(find(page.reviewDialog.contentItem, "reviewFieldBox-stack").enabled, true)
            verify(find(page.reviewDialog.contentItem, "reviewText").text.indexOf("component") >= 0)
        }
        function test_with_no_address_the_dialog_cannot_send() {
            oneReport()
            CrashReports.openReview("crash-1-gui")
            page.reviewDialog.open()
            compare(find(page.reviewDialog.contentItem, "reviewSend").enabled, false)
            verify(find(page.reviewDialog.contentItem, "reviewTarget").text.indexOf("nothing can be sent") >= 0)
            verify(find(page.reviewDialog.contentItem, "reviewCopy").enabled)
            verify(find(page.reviewDialog.contentItem, "reviewSave").enabled)
        }
        function test_unticking_a_field_changes_the_text_and_send_posts_the_shown_text_once() {
            CrashReports.setUploadUrl("https://crash.example.invalid/in")
            oneReport()
            CrashReports.openReview("crash-1-gui")
            page.reviewDialog.open()
            const dlg = page.reviewDialog.contentItem
            verify(find(dlg, "reviewText").text.indexOf("log_tail") >= 0)
            CrashReports.setField("log_tail", false)
            verify(find(dlg, "reviewText").text.indexOf("log_tail") < 0)
            compare(CrashReports.sent.length, 0)
            const shown = find(dlg, "reviewText").text
            find(dlg, "reviewSend").clicked()
            compare(CrashReports.sent.length, 1)
            compare(CrashReports.sent[0], shown)
        }
        function test_delete_one_and_delete_all() {
            oneReport()
            find(page, "reportDelete").clicked()
            compare(CrashReports.reports.length, 0)
            oneReport()
            find(page, "deleteAll").clicked()
            verify(CrashReports.calls.indexOf("deleteAll") < 0, "asks first")
            page.closePopups()
        }
    }
}
