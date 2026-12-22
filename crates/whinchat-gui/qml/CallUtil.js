.pragma library

// Pure helpers of the call views (tested in tst_calls.qml).

// 65 seconds is "1:05", 3725 seconds is "1:02:05"; a negative or missing time is "0:00".
function clock(ms) {
    const total = Math.max(0, Math.floor((ms > 0 ? ms : 0) / 1000))
    const h = Math.floor(total / 3600)
    const m = Math.floor((total % 3600) / 60)
    const s = total % 60
    const two = n => (n < 10 ? "0" : "") + n
    return h > 0 ? h + ":" + two(m) + ":" + two(s) : m + ":" + two(s)
}

// The states in which a call has a window of its own (the ring has the ring window).
function hasWindow(state) {
    return state === "calling" || state === "connecting" || state === "active" || state === "reconnecting"
}

function find(calls, account, call) {
    for (const c of calls)
        if (c.account === account && c.call === call)
            return c
    return null
}

// The log line of a call that is over (the newest wins); null while it is not in the log.
function ended(log, account, call) {
    for (const e of log)
        if (e.account === account && e.call === call)
            return e
    return null
}

// The text key that says why a call ended; a missed call is "missed". The network rule that
// stopped a call (`netBlock`, a `call-net-*` key) is the more exact reason and wins.
function endKey(entry) {
    if (!entry)
        return ""
    if (entry.netBlock)
        return entry.netBlock
    return entry.outcome === "missed" ? "call-end-missed" : "call-end-" + entry.reason
}

// How many bars (0 to 3) the quality shows.
function bars(quality) {
    return quality === "good" ? 3 : quality === "fair" ? 2 : quality === "poor" ? 1 : 0
}

// The peers to draw as tiles: the ones the backend named, or the one person of a 1:1 call.
function tiles(row) {
    if (row.peers && row.peers.length > 0)
        return row.peers.map(p => ({ id: p.id, name: p.name }))
    return [{ id: "", name: row.peer }]
}

// Whether the key press is the push-to-talk key: its Qt key code (`CallDevices.pttKeyCode`, 0 for
// none), pressed without Ctrl, Alt or Meta (those are shortcuts), while push to talk is on.
function isPtt(key, modifiers, pttKeyCode, enabled) {
    return enabled && pttKeyCode !== 0 && key === pttKeyCode && (modifiers & (0x04000000 | 0x08000000 | 0x10000000)) === 0
}
