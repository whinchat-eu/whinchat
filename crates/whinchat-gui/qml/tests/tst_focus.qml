import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// Focus profiles (quick switch, settings page) and the alarm settings.
Item {
    width: 900; height: 1400
    FocusMenu { id: menu }
    SettingsFocus { id: focusPage; width: 800; height: 1000 }
    SettingsAlarm { id: alarmPage; width: 800; height: 1000 }

    TestCase {
        name: "Focus"; when: windowShown

        function init() {
            App.language = "en"
            App.init()
            Focus.calls = []
            Focus.end()
            Focus.calls = []
            Focus.profiles = [{ id: "work", name: "Deep work", presence: "busy", accounts: [], muteAccounts: [], muteAreas: [], muteConversations: [], policy: "alarm", autoEndMinutes: 0, schedule: [] }]
            Focus.alarm = ({ version: 1, enabled: false, sound: true, contacts: [], senders: [], keywords: [] })
        }
        function calls(name) { return Focus.calls.filter(c => c.name === name) }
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
        function button(root, text) {
            const l = all(root, it => it instanceof AppButton && it.visible && it.text === text)
            return l.length > 0 ? l[0] : null
        }

        function test_menu_shows_off_then_the_running_profile() {
            compare(menu.label, "Focus off")
            verify(!menu.running)
            Focus.start("work", 0)
            verify(menu.running)
            compare(menu.label, "Focus: Deep work")
            Focus.start("work", 30)
            verify(menu.label.indexOf("until") > 0)
            Focus.end()
            compare(menu.label, "Focus off")
        }
        function test_page_lists_profiles_and_starts_them() {
            compare(focusPage.cards.count, 1)
            const start = button(focusPage, "Start")
            verify(start !== null)
            start.clicked()
            compare(calls("start").length, 1)
            compare(calls("start")[0].args[0], "work")
            verify(button(focusPage, "End focus") !== null)
        }
        function test_do_not_disturb_with_policy_all_says_only_the_alarm_arrives() {
            const hint = () => all(focusPage, it => it.objectName === "policyHint" && it.visible)[0].text
            Focus.profiles = [Object.assign({}, Focus.profiles[0], { presence: "busy", policy: "all" })]
            wait(50)
            compare(hint(), App.tr("focus-policy-hint-all", 0))
            Focus.profiles = [Object.assign({}, Focus.profiles[0], { presence: "dnd", policy: "all" })]
            wait(50)
            compare(hint(), App.tr("focus-policy-hint-all-dnd", 0))
            Focus.profiles = [Object.assign({}, Focus.profiles[0], { presence: "dnd", policy: "none" })]
            wait(50)
            compare(hint(), App.tr("focus-policy-hint-none", 0))
        }
        function test_page_makes_a_new_profile() {
            const b = button(focusPage, "New profile")
            verify(b !== null)
            b.clicked()
            compare(calls("saveProfile").length, 1)
            compare(focusPage.cards.count, 2)
            const p = JSON.parse(calls("saveProfile")[0].args[0])
            compare(p.policy, "alarm")
            compare(p.id, "")
        }
        function test_alarm_is_off_by_default_and_switches() {
            compare(alarmPage.alarm.enabled, false)
            const rows = all(alarmPage, it => it instanceof SwitchRow && it.label === "Alarm mode")
            compare(rows.length, 1)
            rows[0].toggledTo(true)
            compare(calls("setAlarmEnabled").length, 1)
            compare(alarmPage.alarm.enabled, true)
        }
        function test_alarm_keywords_are_added_and_removed() {
            alarmPage.keywordField.text = "  Urgent "
            alarmPage.addKeyword()
            compare(calls("addKeyword").length, 1)
            compare(calls("addKeyword")[0].args[0], "Urgent")
            compare(alarmPage.alarm.keywords.length, 1)
            compare(alarmPage.alarm.keywords[0].text, "urgent")
            Focus.removeKeyword(0)
            compare(alarmPage.alarm.keywords.length, 0)
        }
        function test_empty_keyword_is_ignored() {
            alarmPage.keywordField.text = "   "
            alarmPage.addKeyword()
            compare(calls("addKeyword").length, 0)
        }
        function test_alarm_test_button() {
            const b = button(alarmPage, "Test alarm")
            verify(b !== null)
            b.clicked()
            compare(calls("testAlarm").length, 1)
        }
    }
}
