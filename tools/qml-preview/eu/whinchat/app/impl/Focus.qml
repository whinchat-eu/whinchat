pragma Singleton
import QtQuick

// Mock of the `Focus` singleton from docs/gui-contract.md: the focus profiles and the alarm
// mode. A profile starts and ends on a call; `calls` records what the interface asked for.
QtObject {
    id: root

    property var calls: []
    property var profiles: [
        { id: "work", name: "Deep work", presence: "busy", accounts: [], muteAccounts: [], muteAreas: [], muteConversations: [], policy: "alarm", autoEndMinutes: 0, schedule: [] }
    ]
    property string activeId: ""
    property string activeName: ""
    property double endMs: 0
    // The shared status that is on: {presence, accounts}, or null.
    property var shared: null
    property var peers: [
        { account: "corp:demo", name: "Work", state: "ok" },
        { account: "selfhosted:demo", name: "Club", state: "ok" },
        { account: "telegram:demo", name: "Family", state: "skipped-capability" }
    ]
    readonly property string peersJson: JSON.stringify(peers)
    property var alarm: ({ version: 1, enabled: false, sound: true, contacts: [], senders: [], keywords: [] })
    readonly property string profilesJson: JSON.stringify(profiles)
    readonly property string activeJson: activeId === "" ? "null" : JSON.stringify({ id: activeId, name: activeName, presence: shared ? shared.presence : "busy", policy: shared ? "all" : "alarm", startedMs: 0, endMs: endMs, bySchedule: false, ending: false, shared: shared !== null, results: [] })
    readonly property string alarmJson: JSON.stringify(alarm)

    function note(name, args) {
        const c = calls.slice()
        c.push({ name: name, args: args })
        calls = c
    }
    function patchAlarm(patch) { alarm = Object.assign({}, alarm, patch) }
    function init() {}
    function start(id, minutes) {
        note("start", [id, minutes])
        const p = profiles.find(x => x.id === id)
        if (!p)
            return
        shared = null
        activeId = id
        activeName = p.name
        const m = minutes > 0 ? minutes : p.autoEndMinutes
        endMs = m > 0 ? Date.now() + m * 60000 : 0
    }
    function share(presence, accountsJson, until) {
        note("share", [presence, accountsJson, until])
        shared = { presence: presence, accounts: JSON.parse(accountsJson) }
        activeId = ":shared"
        activeName = ""
        endMs = Date.now() + 3600000
    }
    function end() {
        note("end", [])
        shared = null
        activeId = ""
        activeName = ""
        endMs = 0
    }
    function saveProfile(json) {
        note("saveProfile", [json])
        const p = JSON.parse(json)
        if (!p.id)
            p.id = "p" + (profiles.length + 1)
        const at = profiles.findIndex(x => x.id === p.id)
        const list = profiles.slice()
        if (at >= 0)
            list[at] = p
        else
            list.push(p)
        profiles = list
    }
    function deleteProfile(id) {
        note("deleteProfile", [id])
        profiles = profiles.filter(p => p.id !== id)
        if (activeId === id)
            end()
    }
    function setAlarmEnabled(on) { note("setAlarmEnabled", [on]); patchAlarm({ enabled: on }) }
    function setAlarmSound(on) { note("setAlarmSound", [on]); patchAlarm({ sound: on }) }
    function setAlarmContact(id, on) {
        note("setAlarmContact", [id, on])
        patchAlarm({ contacts: alarm.contacts.filter(c => c !== id).concat(on ? [id] : []) })
    }
    function setAlarmSender(accountId, person, name, on) {
        note("setAlarmSender", [accountId, person, name, on])
        const rest = alarm.senders.filter(s => !(s.account === accountId && s.person === person))
        patchAlarm({ senders: on ? rest.concat([{ account: accountId, person: person, name: name }]) : rest })
    }
    function addKeyword(text, wholeWord) {
        note("addKeyword", [text, wholeWord])
        patchAlarm({ keywords: alarm.keywords.concat([{ text: String(text).toLowerCase(), wholeWord: wholeWord }]) })
    }
    function removeKeyword(index) {
        note("removeKeyword", [index])
        patchAlarm({ keywords: alarm.keywords.filter((_, i) => i !== index) })
    }
    function testAlarm() { note("testAlarm", []) }
}
