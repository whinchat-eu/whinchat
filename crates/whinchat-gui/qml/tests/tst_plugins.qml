import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 700; height: 900
    SettingsPlugins { id: page; width: 660; height: 880 }

    TestCase {
        name: "Plugins"; when: windowShown
        function plugin(name, hosts, perms, extra) {
            return Object.assign({
                name: name, version: "0.1.0", description: "EXPERIMENTAL sample", hosts: hosts,
                declared: perms.map(p => ({ id: p, granted: false })),
                enabled: false, state: "off", reason: "", retryIn: null,
                canTest: hosts.length > 0 && hosts.every(h => h.endsWith(".invalid")),
                test: { state: "", count: 0, first: "", error: "" } }, extra || {})
        }
        function init() {
            App.language = "en"
            App.init()
            App.pluginsEnabled = false
            App.lastGrant = null
            App.pluginList = [
                plugin("gif-search-mock", ["gifs.example.invalid", "cdn.example.invalid"], ["net.http_get", "log"]),
                plugin("notes", [], ["log"])
            ]
            App.publishPlugins()
            page.grantDialog.close()
        }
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
        function card(name) { return find(page, "plugin-" + name) }
        function press(button) {
            verify(button)
            button.forceActiveFocus()
            keyClick(Qt.Key_Space)
        }

        function test_off_by_default_shows_the_switch_and_no_plugin() {
            compare(App.pluginsEnabled, false)
            verify(find(page, "masterSwitch").visible)
            compare(find(page, "masterSwitch").checked, false)
            compare(card("gif-search-mock"), null)
            verify(!find(page, "none").visible)
            verify(!find(page, "rescanButton").visible)
            verify(find(page, "unavailable") && !find(page, "unavailable").visible)
        }
        function test_the_switch_lists_the_plugins_all_off_and_not_granted() {
            press(find(page, "masterSwitch"))
            compare(App.pluginsEnabled, true)
            const c = card("gif-search-mock")
            verify(c)
            compare(find(c, "state").text, "Off")
            compare(find(c, "enable").checked, false)
            compare(findAll(c, "granted").map(g => g.text).join(), "Not allowed,Not allowed")
            verify(find(c, "hosts").text.indexOf("gifs.example.invalid, cdn.example.invalid") >= 0)
            verify(card("notes"))
            verify(!find(page, "none").visible)
            verify(find(page, "rescanButton").visible)
        }
        function test_a_plugin_is_switched_on_and_off() {
            App.setPluginsEnabled(true)
            const c = card("gif-search-mock")
            press(find(c, "enable"))
            compare(find(card("gif-search-mock"), "state").text, "On, starts when used")
            press(find(card("gif-search-mock"), "enable"))
            compare(find(card("gif-search-mock"), "state").text, "Off")
        }
        function test_the_grant_dialog_lists_exactly_the_requested_hosts() {
            App.setPluginsEnabled(true)
            const row = find(card("gif-search-mock"), "perm-net.http_get")
            press(find(row, "grantButton"))
            const d = page.grantDialog
            tryCompare(d, "opened", true)
            compare(findAll(d.contentItem, "grantHost").map(h => h.text).join(), "gifs.example.invalid,cdn.example.invalid")
            verify(find(d.contentItem, "grantText").text.indexOf("gif-search-mock") >= 0)
            // Cancel grants nothing.
            press(find(d.contentItem, "grantCancel"))
            tryCompare(d, "opened", false)
            compare(App.lastGrant, null)
            compare(find(find(card("gif-search-mock"), "perm-net.http_get"), "granted").text, "Not allowed")
            // Allow grants exactly what was shown.
            press(find(find(card("gif-search-mock"), "perm-net.http_get"), "grantButton"))
            tryCompare(d, "opened", true)
            press(find(d.contentItem, "grantAllow"))
            compare(App.lastGrant.hosts, "gifs.example.invalid,cdn.example.invalid")
            compare(App.lastGrant.permission, "net.http_get")
            const after = find(card("gif-search-mock"), "perm-net.http_get")
            compare(find(after, "granted").text, "Allowed")
            verify(find(after, "revokeButton").visible)
            verify(!find(after, "grantButton").visible)
        }
        function test_the_log_permission_dialog_has_no_hosts() {
            App.setPluginsEnabled(true)
            press(find(find(card("notes"), "perm-log"), "grantButton"))
            const d = page.grantDialog
            tryCompare(d, "opened", true)
            compare(findAll(d.contentItem, "grantHost").length, 0)
            verify(find(d.contentItem, "grantText").text.indexOf("notes") >= 0)
            d.close()
        }
        function test_revoke_takes_the_permission_back() {
            App.setPluginsEnabled(true)
            App.grantPlugin("gif-search-mock", "net.http_get", "gifs.example.invalid,cdn.example.invalid")
            const row = find(card("gif-search-mock"), "perm-net.http_get")
            press(find(row, "revokeButton"))
            compare(find(find(card("gif-search-mock"), "perm-net.http_get"), "granted").text, "Not allowed")
        }
        function test_test_plugin_shows_the_result_of_the_mock_call() {
            App.setPluginsEnabled(true)
            App.setPluginEnabled("gif-search-mock", true)
            // Only a mock plugin (hosts of .invalid names) can be tested; the other has no button.
            verify(find(card("gif-search-mock"), "testButton").visible)
            verify(!find(card("notes"), "testButton").visible)
            compare(find(card("gif-search-mock"), "testResult").text.indexOf("harmless search") >= 0, true)
            press(find(card("gif-search-mock"), "testButton"))
            compare(find(card("gif-search-mock"), "testResult").text, "Test failed: plugin failed: net.http_get not granted")
            App.grantPlugin("gif-search-mock", "net.http_get", "gifs.example.invalid,cdn.example.invalid")
            press(find(card("gif-search-mock"), "testButton"))
            compare(find(card("gif-search-mock"), "testResult").text, "Test passed: 1 results, first: Mock cat")
            compare(find(card("gif-search-mock"), "state").text, "Running")
        }
        function test_a_failed_plugin_shows_why_and_can_be_tried_again() {
            App.pluginList = [plugin("gif-search-mock", ["gifs.example.invalid"], ["net.http_get"],
                { enabled: true, state: "failed", reason: "the plugin process stopped", retryIn: 4 })]
            App.setPluginsEnabled(true)
            const c = card("gif-search-mock")
            compare(find(c, "state").text, "Failed")
            compare(find(c, "reason").text, "the plugin process stopped")
            compare(find(c, "retryIn").text, "Next try in 4 s.")
            press(find(c, "retryButton"))
            compare(find(card("gif-search-mock"), "state").text, "On, starts when used")
            // Given up: no countdown.
            App.pluginList = [plugin("gif-search-mock", [], ["log"], { enabled: true, state: "failed", reason: "x", retryIn: null })]
            App.publishPlugins()
            compare(find(card("gif-search-mock"), "retryIn").text, "Stopped after repeated failures.")
        }
        function test_without_the_plugin_program_the_page_says_so() {
            App.pluginsJson = JSON.stringify({ available: false, plugins: [], problems: [] })
            verify(find(page, "unavailable").visible)
            App.publishPlugins()
            App.pluginsJson = JSON.stringify({ available: false, plugins: [], problems: [] })
            verify(find(page, "unavailable").visible)
            verify(!find(page, "rescanButton").visible)
        }
        function test_folders_that_did_not_check_out_are_listed_as_plain_text() {
            App.pluginsEnabled = true
            App.pluginsJson = JSON.stringify({ available: true, plugins: [], problems: ["plugin folder bad: <b>x</b> is not a regular file"] })
            compare(find(page, "problem").text, "plugin folder bad: <b>x</b> is not a regular file")
            compare(find(page, "problem").textFormat, Text.PlainText)
            verify(find(page, "none").visible)
        }
    }
}
