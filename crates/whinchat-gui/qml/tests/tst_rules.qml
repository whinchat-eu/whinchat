import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"
import "../RuleForm.js" as F

// Rules: the form functions, the editor and the page (mock App and Rules).
Item {
    width: 800; height: 900
    SettingsRules { id: page; width: 760; height: 860 }

    TestCase {
        name: "Rules"; when: windowShown
        function init() {
            App.language = "en"; App.init()
            Rules.rules = []
            Rules.calls = []
            Rules.statusJson = ""
            Rules.testJson = ""
            Rules.routeCount = 0
            Rules.rejected = false
            page.closePopups()
        }
        function cleanup() { page.closePopups() }
        function find(root, name) {
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return null
                seen.add(it)
                if (it.objectName === name) return it
                for (const c of it.children) { const r = walk(c); if (r) return r }
                if (it.contentItem) return walk(it.contentItem)
                return null
            }
            return walk(root)
        }
        function findAll(root, prefix) {
            const out = []
            const seen = new Set()
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                if (String(it.objectName).indexOf(prefix) === 0) out.push(it)
                for (const c of it.children) walk(c)
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return out
        }
        function press(button) { verify(button); button.forceActiveFocus(); keyClick(Qt.Key_Space) }
        function rule(id, extra) {
            return Object.assign({ id: id, name: "Lunch", enabled: true, match: "all",
                                   conditions: [{ field: "keyword", op: "word", values: ["lunch"] }],
                                   actions: [{ type: "mute" }], stop: false }, extra || {})
        }

        function test_values_are_split_and_a_blank_rule_is_not_valid() {
            compare(F.splitValues(" a, b ,a,, c ").join("|"), "a|b|c")
            compare(F.splitValues("").length, 0)
            const r = F.blank()
            compare(r.conditions.length, 1)
            compare(F.validate(r), "values")
            r.conditions[0].values = ["x"]
            compare(F.validate(r), "actions")
            const m = F.withAction(r, "mute", true, "")
            compare(F.validate(m), "")
            compare(F.hasAction(m, "mute"), true)
            compare(F.hasAction(F.withAction(m, "mute", false, ""), "mute"), false)
            // an area action needs the area
            compare(F.validate(F.withAction(r, "area", true, "")), "actions")
            compare(F.validate(F.withAction(r, "area", true, "area-w")), "")
            r.conditions[0].values = ["x".repeat(101)]
            compare(F.validate(F.withAction(r, "mute", true, "")), "long")
            while (r.conditions.length < 6) r.conditions.push(F.blankCondition("sender"))
            compare(F.validate(F.withAction(r, "mute", true, "")), "conditions")
        }
        function test_the_json_has_no_id_for_a_new_rule_and_keeps_it_for_an_old_one() {
            const r = F.withAction(F.blank(), "never_mute", true, "")
            r.conditions[0].values = ["urgent"]
            r.name = "  Alarm  "
            const o = JSON.parse(F.toJson(r))
            compare(o.id, undefined)
            compare(o.name, "Alarm")
            compare(o.actions[0].type, "never_mute")
            r.id = "r-1"
            compare(JSON.parse(F.toJson(r)).id, "r-1")
            compare(F.keyOf("low_priority"), "low-priority")
            compare(F.ops("account").join(), "is")
            compare(F.ops("keyword").join(), "word,contains")
        }

        function test_the_page_lists_the_rules_in_words_and_the_empty_page_says_so() {
            verify(find(page, "empty").visible)
            Rules.rules = [rule("r-1"), rule("r-2", { name: "", match: "any", stop: true,
                conditions: [{ field: "sender", op: "contains", values: ["Bravo", "Delta"] }, { field: "keyword", op: "contains", values: ["fyi"] }],
                actions: [{ type: "no_notification" }, { type: "low_priority" }] })]
            verify(!find(page, "empty").visible)
            const one = find(page, "rule-r-1")
            compare(find(one, "if").text, "If Word in the text is the word \u201clunch\u201d")
            compare(find(one, "then").text, "Then Mute the conversation")
            const two = find(page, "rule-r-2")
            compare(find(two, "if").text, "If Sender contains \u201cBravo\u201d / \u201cDelta\u201d or Word in the text contains \u201cfyi\u201d")
            verify(find(two, "then").text.indexOf("No notification for this message, Sort lower") >= 0)
            verify(find(two, "then").text.indexOf("Stop here") >= 0)
            verify(!find(one, "up").enabled)
            verify(find(one, "down").enabled)
            verify(!find(two, "down").enabled)
        }
        function test_the_page_moves_switches_and_deletes_through_the_core() {
            Rules.rules = [rule("r-1"), rule("r-2")]
            press(find(find(page, "rule-r-2"), "up"))
            compare(Rules.calls.filter(c => c[0] === "moveRule")[0].slice(1).join(), "r-2,true")
            const sw = find(find(page, "rule-r-1"), "enabled")
            press(sw)
            compare(Rules.calls.filter(c => c[0] === "setEnabled").length, 1)
            press(find(find(page, "rule-r-1"), "delete"))
            tryCompare(page.deleteDialog, "opened", true)
            compare(Rules.calls.filter(c => c[0] === "remove").length, 0, "asks first")
            let go = null
            const walk = it => { for (const c of it.children) { if (c instanceof AppButton && c.text === "Delete") go = c; walk(c) } }
            walk(page.deleteDialog.contentItem)
            press(go)
            compare(Rules.calls.filter(c => c[0] === "remove")[0][1], "r-1")
        }
        function test_the_editor_builds_a_rule_and_saves_it() {
            press(find(page, "addRule"))
            const ed = page.editor
            tryCompare(ed, "opened", true)
            ed.nameInput.text = "Newsletters"
            const values = find(ed.contentItem, "values-0")
            values.text = "unsubscribe, newsletter"
            values.textEdited()
            press(find(ed.contentItem, "action-no-notification") || find(ed.contentItem, "action-no_notification"))
            wait(20)
            press(ed.saveButton)
            tryCompare(ed, "visible", false)
            const saved = JSON.parse(Rules.calls.find(c => c[0] === "save")[1])
            compare(saved.name, "Newsletters")
            compare(saved.conditions[0].field, "keyword")
            compare(saved.conditions[0].values.join(), "unsubscribe,newsletter")
            compare(saved.actions[0].type, "no_notification")
            compare(saved.id, undefined)
            compare(Rules.rules.length, 1)
            verify(find(page, "status").visible)
            compare(find(page, "status").text, "Rule saved. 1 in the list.")
        }
        function test_the_editor_does_not_save_a_form_with_a_problem() {
            page.editor.startNew()
            tryCompare(page.editor, "opened", true)
            press(page.editor.saveButton)
            compare(page.editor.error, "values")
            verify(find(page.editor.contentItem, "formError").visible)
            compare(find(page.editor.contentItem, "formError").text, "Every condition needs at least one value, at most ten.")
            compare(Rules.calls.filter(c => c[0] === "save").length, 0)
            verify(page.editor.visible)
        }
        function test_conditions_are_added_up_to_five_and_removed() {
            page.editor.startNew()
            tryCompare(page.editor, "opened", true)
            for (let i = 0; i < 6; i++) {
                const add = find(page.editor.contentItem, "addCondition")
                if (add.visible) press(add)
            }
            compare(page.editor.conditionCount, 5)
            verify(!find(page.editor.contentItem, "addCondition").visible)
            verify(find(page.editor.contentItem, "matchAny").visible)
            page.editor.removeCondition(0)
            compare(page.editor.conditionCount, 4)
        }
        function test_an_account_condition_picks_accounts_not_text() {
            page.editor.startNew()
            tryCompare(page.editor, "opened", true)
            press(find(page.editor.contentItem, "field-account"))
            compare(page.editor.rule.conditions[0].field, "account")
            verify(!find(page.editor.contentItem, "values-0").visible)
            const first = findAll(page.editor.contentItem, "account-")[0]
            verify(first)
            press(first)
            compare(page.editor.rule.conditions[0].values.length, 1)
            press(first)
            compare(page.editor.rule.conditions[0].values.length, 0)
        }
        function test_the_test_button_asks_the_core_and_shows_the_hits() {
            page.editor.startNew()
            tryCompare(page.editor, "opened", true)
            const values = find(page.editor.contentItem, "values-0")
            values.text = "lunch"
            values.textEdited()
            press(find(page.editor.contentItem, "test"))
            const probe = JSON.parse(Rules.calls.find(c => c[0] === "test")[1])
            compare(probe.actions[0].type, "mute", "the test needs an action: a harmless one is added")
            tryCompare(find(page.editor.contentItem, "testResult"), "visible", true)
            compare(find(page.editor.contentItem, "testResult").text, "2 of the last 12 messages would match.")
            compare(findAll(page.editor.contentItem, "testMatch").length, 2)
            compare(Rules.rules.length, 0, "testing saves nothing")
        }
        function test_a_refused_import_and_a_rejected_file_are_shown() {
            Rules.rejected = true
            verify(find(page, "rejected").visible)
            Rules.statusJson = JSON.stringify({ op: "import", ok: false, error: "not-rules", rule: 0 })
            compare(find(page, "status").text, "That is not a rules file.")
            Rules.statusJson = JSON.stringify({ op: "import", ok: false, error: "rule", rule: 3 })
            compare(find(page, "status").text, "Rule 3 is not valid.")
            Rules.statusJson = JSON.stringify({ op: "import", ok: true, count: 4, warnings: ["x", "y"] })
            compare(find(page, "status").text, "Imported. 4 rules in the list. 2 entries of the file were ignored.")
        }
        function test_the_routes_can_be_undone_and_the_scheduled_list_is_reachable() {
            verify(!find(page, "clearRoutes").visible)
            Rules.routeCount = 2
            verify(find(page, "clearRoutes").visible)
            press(find(page, "clearRoutes"))
            compare(Rules.calls.filter(c => c[0] === "clearRoutes").length, 1)
            const asked = []
            page.scheduledRequested.connect(() => asked.push(1))
            press(find(page, "showScheduled"))
            compare(asked.length, 1)
        }
    }
}
