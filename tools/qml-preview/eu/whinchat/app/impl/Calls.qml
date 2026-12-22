pragma Singleton
import QtQuick

// Mock of the `Calls` singleton from docs/gui-contract.md: the calls, the log, the rules and the
// actions. The actions are recorded in `actions`; a test sets `calls`, `log` and `rules` and
// reads what the interface asked for. Frames: a flat grey picture.
QtObject {
    id: root

    property int revision: 1
    property var calls: []
    property var log: []
    property var notices: []
    // What the policy allows and the person chose (core/callsjson.rs `rules_json`).
    property var rules: ({
        locked: false, callsAllowed: true, videoAllowed: true, screenShareAllowed: true,
        prefs: { ringSound: true, ringVolume: 70, notify: true } })
    // The kind of conversation by key "account|conv": `direct`, `group` or "" (a test sets it).
    property var kinds: ({})
    property string accountsJson: JSON.stringify({ a1: { name: "Demo account", color: "#3a6593", abbr: "DA" }, "corp:alpha": { name: "Demo account", color: "#3a6593", abbr: "DA" }, "corp:beta": { name: "Second account", color: "#8a4b2a", abbr: "SA" } })
    property var actions: []

    readonly property string callsJson: JSON.stringify(calls)
    readonly property string logJson: JSON.stringify(log)
    readonly property string noticesJson: JSON.stringify(notices)
    readonly property string rulesJson: JSON.stringify(rules)
    readonly property int ringing: calls.filter(c => c.state === "ringing" && !c.silent).length
    readonly property int heldBack: calls.filter(c => c.state === "ringing" && c.silent).length
    readonly property int missedUnseen: log.filter(e => e.outcome === "missed" && !e.seen).length

    function note(name, args) {
        const a = actions.slice()
        a.push({ name: name, args: args })
        actions = a
    }
    function touch() { revision++ }
    function setCalls(list) { calls = list; touch() }
    function setLog(list) { log = list; touch() }
    function patchRules(patch) { rules = Object.assign({}, rules, patch); touch() }
    function patchPrefs(patch) {
        rules = Object.assign({}, rules, { prefs: Object.assign({}, rules.prefs, patch) })
        touch()
    }
    // A call as the core's JSON has it.
    function make(over) {
        return Object.assign({ account: "a1", call: "k1", conversation: "c1", peer: "Demo Bravo",
            direction: "incoming", kind: "audio", state: "ringing", security: "none", group: false,
            connection: "unknown", hideIp: false, muted: false, videoOn: false, sharing: false, sharingAsking: false, screenNote: "", silent: false,
            quality: "unknown", rttMs: null, startedMs: Date.now(), activeMs: 0, peers: [] }, over || {})
    }

    function init() {}
    function start(accountId, convId, kind) { note("start", [accountId, convId, kind]) }
    function accept(accountId, callId, kind) { note("accept", [accountId, callId, kind]) }
    function decline(accountId, callId) { note("decline", [accountId, callId]) }
    function hangup(accountId, callId) { note("hangup", [accountId, callId]) }
    function silence(accountId, callId) { note("silence", [accountId, callId]) }
    function setMute(accountId, callId, muted) { note("setMute", [accountId, callId, muted]) }
    function setVideo(accountId, callId, on) { note("setVideo", [accountId, callId, on]) }
    function setScreenShare(accountId, callId, on) { note("setScreenShare", [accountId, callId, on]) }
    function markSeen(accountId) {
        note("markSeen", [accountId])
        log = log.map(e => (accountId === "" || e.account === accountId) ? Object.assign({}, e, { seen: true }) : e)
        touch()
    }
    function setPref(key, value) {
        note("setPref", [key, value])
        const v = value === "true" ? true : value === "false" ? false : (/^\d+$/.test(value) ? Number(value) : value)
        patchPrefs({ [key]: v })
    }
    function kindOf(accountId, convId, rev) { return kinds[accountId + "|" + convId] || "" }
    function frameUrl(accountId, callId, tick) { return "" }
}
