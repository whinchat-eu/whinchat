import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 700; height: 1000
    SettingsPolicy { id: policy; width: 660; height: 900 }
    SettingsNetwork { id: network; width: 660; height: 900 }
    SettingsSupport { id: support; width: 660; height: 900 }
    SettingsPlugins { id: plugins; width: 660; height: 900 }

    TestCase {
        name: "Policy"; when: windowShown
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
            App.policyJson = JSON.stringify({ present: false, active: false, files: [], warnings: [], locked: {}, rules: [] })
            App.netJson = JSON.stringify({ mode: "system", url: "", user: "", noProxy: "", hasPassword: false, ca: [], error: "", systemProxy: "" })
            App.supportJson = ""
            App.proxyCalls = []
            App.supportCalls = []
        }

        function test_no_policy_says_so_and_locks_nothing() {
            verify(find(policy, "policyNone").visible)
            compare(findAll(policy, "policyLocked").length, 0)
            compare(Util.policyLock(App.policyJson, "check_updates"), null)
            verify(find(plugins, "masterSwitch").enabled)
            compare(find(plugins, "policyNote").visible, false)
        }

        function test_a_policy_is_listed_with_its_files_and_a_locked_switch_is_disabled() {
            App.policyJson = JSON.stringify({ present: true, active: true,
                files: [{ name: "10-org.toml", description: "Managed by IT", ignored: "" },
                        { name: "20-bad.toml", description: "", ignored: "writable by group or others" }],
                warnings: ["20-bad.toml: ignored (writable by group or others)"],
                locked: { plugins_enabled: { value: false, source: "10-org.toml" } },
                rules: [{ id: "backends", value: "talk, matrix", source: "10-org.toml" },
                        { id: "ai", value: "forbidden", source: "10-org.toml" }] })
            compare(find(policy, "policyNone").visible, false)
            compare(findAll(policy, "policyFile").length, 2)
            compare(findAll(policy, "policyLocked").length, 1)
            compare(findAll(policy, "policyRule").length, 2)
            compare(findAll(policy, "policyWarning").length, 1)
            verify(findAll(policy, "policyLocked")[0].text.indexOf("10-org.toml") >= 0)
            compare(find(plugins, "masterSwitch").enabled, false)
            compare(find(plugins, "policyNote").visible, true)
            verify(find(plugins, "policyNote").text.indexOf("10-org.toml") >= 0)
        }

        function test_the_proxy_asks_for_https_when_there_are_credentials() {
            App.netJson = JSON.stringify({ mode: "manual", url: "http://proxy.example.invalid:3128", user: "alice",
                noProxy: "", hasPassword: true, ca: [], error: "", systemProxy: "" })
            compare(find(network, "proxyPlainWarning").visible, true)
            compare(find(network, "proxySave").enabled, false)
            find(network, "proxyUrl").text = "https://proxy.example.invalid:3128"
            compare(find(network, "proxyPlainWarning").visible, false)
            compare(find(network, "proxySave").enabled, true)
        }

        function test_each_path_shows_whether_it_uses_the_proxy() {
            App.netJson = JSON.stringify({ mode: "manual", url: "http://proxy.example.invalid:3128", user: "", noProxy: "",
                hasPassword: false, ca: [], error: "", systemProxy: "",
                paths: [{ id: "plugins", via: "proxy" }, { id: "telegram", via: "refused" }, { id: "summary", via: "local" }] })
            const rows = findAll(network, "netPathVia")
            compare(rows.length, 3)
            compare(rows[0].text, App.tr("net-via-proxy", App.revision))
            compare(rows[2].text, App.tr("net-via-local", App.revision))
        }

        function test_authorities_are_listed_with_their_fingerprint() {
            App.netJson = JSON.stringify({ mode: "system", url: "", user: "", noProxy: "", hasPassword: false,
                ca: [{ fp: "AA:BB", label: "corp-ca.pem" }], error: "", systemProxy: "" })
            compare(findAll(network, "caLabel").length, 1)
            compare(findAll(network, "caFingerprint")[0].text, "AA:BB")
        }

        function test_the_support_page_shows_the_result() {
            compare(find(support, "supportDone").visible, false)
            App.supportJson = JSON.stringify({ state: "done", name: "whinchat-support-1.tar.gz" })
            compare(find(support, "supportDone").visible, true)
            verify(find(support, "supportDone").text.indexOf("whinchat-support-1.tar.gz") >= 0)
            App.supportJson = JSON.stringify({ state: "failed", name: "" })
            compare(find(support, "supportFailed").visible, true)
            compare(find(support, "supportHosts").checked, false)
        }
    }
}
