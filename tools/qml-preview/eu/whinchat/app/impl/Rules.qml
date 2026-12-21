pragma Singleton
import QtQuick

// Mock of the `Rules` singleton from docs/gui-contract.md: the list of rules in memory, with
// the same answers the core gives (status of the last action, test of a rule). `calls`
// records what the interface asked for; `testOverride` replaces the answer of a test.
QtObject {
    id: root

    property var rules: []
    property string statusJson: ""
    property string testJson: ""
    property int routeCount: 0
    property bool rejected: false
    property var calls: []
    property string testOverride: ""

    readonly property string rulesJson: JSON.stringify(rules)

    function log(call) { calls = calls.concat([call]) }
    function init() {}
    function say(op, ok, extra) { statusJson = JSON.stringify(Object.assign({ op: op, ok: ok }, extra || {})) }
    function save(json) {
        log(["save", json])
        const r = JSON.parse(json)
        if (!r.conditions || r.conditions.length === 0 || !r.actions || r.actions.length === 0) {
            say("save", false, { error: "rule", rule: 1 })
            return
        }
        if (!r.id)
            r.id = "r-" + String(rules.length + 1).padStart(12, "0")
        const at = rules.findIndex(x => x.id === r.id)
        const list = rules.slice()
        if (at >= 0)
            list[at] = r
        else
            list.push(r)
        rules = list
        say("save", true, { count: rules.length, warnings: [] })
    }
    function remove(id) {
        log(["remove", id])
        rules = rules.filter(r => r.id !== id)
        say("delete", true, { count: rules.length, warnings: [] })
    }
    function moveRule(id, up) {
        log(["moveRule", id, up])
        const list = rules.slice()
        const at = list.findIndex(r => r.id === id)
        const to = up ? at - 1 : at + 1
        if (at < 0 || to < 0 || to >= list.length)
            return
        const t = list[at]; list[at] = list[to]; list[to] = t
        rules = list
    }
    function setEnabled(id, on) {
        log(["setEnabled", id, on])
        rules = rules.map(r => r.id === id ? Object.assign({}, r, { enabled: on }) : r)
    }
    function test(json) {
        log(["test", json])
        testJson = testOverride !== "" ? testOverride : JSON.stringify({ ok: true, checked: 12, matches: [
            { account: "corp:alpha", sender: "Demo Bravo", title: "Demo Bravo", text: "lunch at noon?" },
            { account: "corp:alpha", sender: "Demo Charlie", title: "Team", text: "lunch menu" }] })
    }
    function exportTo(path) {
        log(["exportTo", path])
        say("export", true, { count: rules.length, warnings: [] })
    }
    function importFrom(path, replace) {
        log(["importFrom", path, replace])
        say("import", true, { count: rules.length, warnings: [] })
    }
    function clearRoutes() {
        log(["clearRoutes"])
        routeCount = 0
        say("routes", true, { count: 0, warnings: [] })
    }
    function clearStatus() {
        log(["clearStatus"])
        statusJson = ""
        testJson = ""
    }
}
