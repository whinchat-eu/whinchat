pragma Singleton
import QtQuick

// Mock of the `Calendar` singleton from docs/gui-contract.md: the read-only view over the
// accounts that offer a calendar, and the settings of the busy-block mirroring. The
// appointments are invented, a few overlap between the accounts. `calls` records what the
// interface asked for; a test can set `accountOverride` (state of one account) and `pairOverride`.
QtObject {
    id: root

    property bool loading: false
    property double rangeStart: 0
    property double rangeEnd: 0
    // key -> { status, scope, error }: replaces what the mock would show for that account
    property var accountOverride: ({})
    // "source|target" -> fields of the pair (for example canWrite, off)
    property var pairOverride: ({})
    // "source|target" -> { busyBlock, realtime, status }
    property var pairState: ({})
    property var calls: []
    property int stamp: 0

    readonly property var calendarAccounts: {
        App.stamp
        return App.accounts.filter(a => a.capCalendar || accountOverride[a.accountId] !== undefined)
    }
    readonly property bool available: calendarAccounts.length > 0
    readonly property string agendaJson: { stamp; return buildAgenda() }
    readonly property string pairsJson: { stamp; return buildPairs() }

    function log(call) { calls = calls.concat([call]) }
    function init() {}
    function touch() { stamp += 1 }

    function midnight(offsetDays) {
        const d = new Date()
        d.setHours(0, 0, 0, 0)
        d.setDate(d.getDate() + offsetDays)
        return d.getTime()
    }
    // [account, day offset, start hour, length in hours, title (null hides it), status, place]
    readonly property var seeds: [
        ["corp:alpha", 0, 9, 1, "Team sync", "busy", "Room Lighthouse"],
        ["corp:alpha", 0, 14, 1.5, "Project review", "busy", "Room Harbour"],
        ["corp:alpha", 1, 10, 1, "Planning", "tentative", ""],
        ["corp:alpha", 2, 13, 1, "Customer call", "busy", "Online"],
        ["corp:alpha", 4, 9.5, 1, null, "busy", ""],
        ["corp:beta", 0, 12, 1, "Lunch with Sam", "busy", "Corner Cafe"],
        ["corp:beta", 0, 14.5, 1.5, "Dentist", "busy", "Demo Street 5"],
        ["corp:beta", 2, 13.5, 1, "Piano lesson", "busy", ""],
        ["corp:beta", 5, -1, 24, "Family trip", "oof", ""]
    ]

    function allEvents() {
        const out = []
        for (const s of seeds) {
            const a = App.accountOf(s[0])
            if (!a || !a.capCalendar)
                continue
            const allDay = s[2] < 0
            const from = allDay ? midnight(s[1]) : midnight(s[1]) + s[2] * 3600000
            out.push({ id: s[0] + "\u001f" + out.length, account: s[0], abbr: a.abbr, color: a.color,
                       title: s[4] === null ? "" : s[4], startMs: from, endMs: from + s[3] * 3600000,
                       allDay: allDay, status: s[5], location: s[6], mirrored: false, conflict: -1, conflictWith: [] })
        }
        out.sort((x, y) => x.startMs - y.startMs || x.endMs - y.endMs)
        return out
    }

    function buildAgenda() {
        const accounts = calendarAccounts.map(a => Object.assign(
            { key: a.accountId, label: a.label, abbr: a.abbr, color: a.color, status: "ok", scope: "", error: "" },
            accountOverride[a.accountId] || {}))
        // only what is shown can overlap
        const shown = allEvents().filter(e => e.startMs < rangeEnd && e.endMs > rangeStart
                                         && (accounts.find(a => a.key === e.account) || {}).status === "ok")
        // groups of overlapping events of different accounts (all-day and free ones do not count)
        const counts = e => !e.allDay && e.status !== "free"
        const parent = shown.map((e, i) => i)
        const find = i => { while (parent[i] !== i) i = parent[i]; return i }
        const linked = shown.map(() => false)
        for (let i = 0; i < shown.length; ++i) {
            for (let j = i + 1; j < shown.length; ++j) {
                const a = shown[i], b = shown[j]
                if (counts(a) && counts(b) && a.account !== b.account && a.startMs < b.endMs && b.startMs < a.endMs) {
                    parent[find(j)] = find(i)
                    linked[i] = linked[j] = true
                }
            }
        }
        const roots = []
        const conflicts = []
        shown.forEach((e, i) => {
            if (!linked[i])
                return
            const r = find(i)
            let g = roots.indexOf(r)
            if (g < 0) {
                g = roots.push(r) - 1
                conflicts.push({ startMs: e.startMs, endMs: e.endMs, accounts: [], count: 0 })
            }
            e.conflict = g
            conflicts[g].count += 1
            conflicts[g].endMs = Math.max(conflicts[g].endMs, e.endMs)
            if (conflicts[g].accounts.indexOf(e.account) < 0)
                conflicts[g].accounts.push(e.account)
        })
        for (const e of shown) {
            if (e.conflict >= 0)
                e.conflictWith = conflicts[e.conflict].accounts.filter(k => k !== e.account).map(k => App.accountOf(k).label)
        }
        return JSON.stringify({ startMs: rangeStart, endMs: rangeEnd, loading: loading, accounts: accounts,
                                events: shown, conflicts: conflicts })
    }

    function state(src, dst) {
        return pairState[src + "|" + dst] || { busyBlock: false, realtime: false, status: null }
    }
    function buildPairs() {
        const out = []
        for (const s of calendarAccounts) {
            for (const d of calendarAccounts) {
                if (s.accountId === d.accountId || !s.capCalendar || !d.capCalendar)
                    continue
                const st = state(s.accountId, d.accountId)
                out.push(Object.assign({ source: s.accountId, target: d.accountId, targetLabel: d.label,
                                         targetAbbr: d.abbr, targetColor: d.color, busyBlock: st.busyBlock,
                                         realtime: st.realtime, canWrite: true, writeScope: "", off: false,
                                         status: st.status },
                                       pairOverride[s.accountId + "|" + d.accountId] || {}))
            }
        }
        return JSON.stringify(out)
    }
    function setState(src, dst, change) {
        const key = src + "|" + dst
        const next = Object.assign({}, pairState)
        next[key] = Object.assign({}, state(src, dst), change)
        pairState = next
        touch()
    }
    function ownCount(src) { return allEvents().filter(e => e.account === src && !e.allDay && e.status !== "free").length }
    function result(dry, create, stop) {
        return { state: stop ? "stopped" : "done", dry: dry, create: create, update: 0, delete: 0, unchanged: 0,
                 stop: stop || "", failed: 0, atMs: Date.now() }
    }

    function setRange(startMs, endMs) {
        log("range")
        rangeStart = startMs
        rangeEnd = endMs
        touch()
    }
    function refresh(force) { log("refresh " + force); touch() }
    function setBusyBlock(src, dst, on) {
        log("busy " + src + " " + dst + " " + on)
        setState(src, dst, on ? { busyBlock: true } : { busyBlock: false, realtime: false, status: null })
    }
    function setRealtime(src, dst, on, confirmed) {
        log("realtime " + src + " " + dst + " " + on + " " + confirmed)
        if (on && (!confirmed || !state(src, dst).busyBlock))
            return
        setState(src, dst, { realtime: on })
    }
    function dryRun(src, dst) {
        log("dry " + src + " " + dst)
        setState(src, dst, { status: result(true, ownCount(src), "") })
    }
    function mirrorNow(src, dst) {
        log("now " + src + " " + dst)
        const on = state(src, dst).busyBlock
        setState(src, dst, { status: result(false, on ? ownCount(src) : 0, on ? "" : "disabled") })
    }
}
