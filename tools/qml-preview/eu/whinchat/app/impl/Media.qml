pragma Singleton
import QtQuick

// Mock of the `Media` singleton (docs/gui-contract.md, "Media"): the pictures of the viewer, the
// files of a conversation, the player of voice messages and the recorder. Nothing is decoded and
// no sound is made: a test calls `advance(ms)` to let the player's clock run. `calls` records what
// the interface asked for. `pictureSizes` and `clipMs` map a file key to what the core would have made.
QtObject {
    id: root

    property int revision: 0
    property string playingKey: ""
    property bool playing: false
    property bool paused: false
    property int positionMs: 0
    property real speed: 1
    property string playError: ""
    property bool recording: false
    property int recordMs: 0
    property real recordLevel: 0
    property bool recordLimit: false
    property string recordError: ""
    property bool recordPaused: false
    property string recordOwner: ""

    property var calls: []
    property var pictures: ({})
    property var voices: ({})
    // A key maps to {w, h}; a picture the viewer asks for gets that size (default 400 x 300).
    property var pictureSizes: ({})
    // A key maps to a reason: the picture or clip fails with it.
    property var failures: ({})
    // A key maps to the length of the clip in ms (default 3000).
    property var clipMs: ({})
    property int maxSeconds: 300
    // The tests set this to false to see the interface of a backend without voice messages.
    property bool recordAllowed: true
    // What the mock "decoder" returns: a drawing, so the viewer has something to show.
    readonly property string picture: "data:image/svg+xml;utf8," + encodeURIComponent(
        '<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">'
        + '<stop offset="0" stop-color="#2d5f8b"/><stop offset="1" stop-color="#e98b3a"/></linearGradient></defs>'
        + '<rect width="400" height="300" fill="url(#g)"/><circle cx="130" cy="110" r="40" fill="#fff" opacity=".8"/>'
        + '<path d="M0 240 L120 160 L220 220 L300 150 L400 230 V300 H0Z" fill="#12304a" opacity=".7"/></svg>')
    readonly property string pixel: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=="

    function log(call) { calls = calls.concat([call]) }
    function init() {}
    function fileKey(accountId, convId, messageId, attachmentId) {
        return [accountId, convId, messageId, attachmentId].join("|")
    }
    function bump() { revision = revision + 1 }

    // ---- pictures
    function viewImage(accountId, convId, messageId, attachmentId) {
        const k = fileKey(accountId, convId, messageId, attachmentId)
        log("view " + attachmentId)
        if (pictures[k] && pictures[k].state !== "failed")
            return
        const p = Object.assign({}, pictures)
        if (failures[k] !== undefined) {
            p[k] = { state: "failed", reason: failures[k] }
        } else {
            const size = pictureSizes[k] || { w: 400, h: 300 }
            p[k] = { state: "ready", w: size.w, h: size.h }
        }
        pictures = p
        bump()
    }
    function pictureInfo(key, rev) {
        return JSON.stringify(pictures[key] || { state: "none" })
    }
    function pictureUrl(key, rev) {
        return pictures[key] && pictures[key].state === "ready" ? picture : ""
    }

    // ---- the files of a conversation, from the history of the App mock
    function isVoice(a) {
        const mime = (a.mime || "").toLowerCase()
        const name = (a.name || "").toLowerCase()
        return a.kind === "audio" && (mime.startsWith("audio/ogg") || mime.startsWith("audio/opus")
            || name.endsWith(".ogg") || name.endsWith(".opus") || name.endsWith(".oga"))
    }
    function filesJson(accountId, convId) {
        const out = []
        const list = (App.history[accountId + "|" + convId] || []).slice().reverse()
        for (const m of list) {
            if (m.deleted)
                continue
            for (const a of JSON.parse(m.attachmentsJson || "[]"))
                out.push({ messageId: m.id, attachmentId: a.id, name: a.name, size: a.size, mime: a.mime || "", kind: a.kind,
                           voice: isVoice(a), thumb: a.thumb === true, sender: m.sender, sentAtMs: m.sentAtMs || 0, fromMe: m.fromMe === true })
        }
        return JSON.stringify(out)
    }

    // ---- voice messages
    function loadVoice(accountId, convId, messageId, attachmentId) {
        const k = fileKey(accountId, convId, messageId, attachmentId)
        log("load " + attachmentId)
        if (voices[k] && voices[k].state === "ready")
            return
        const v = Object.assign({}, voices)
        if (failures[k] !== undefined) {
            v[k] = { state: "failed", reason: failures[k] }
        } else {
            const peaks = []
            for (let i = 0; i < 64; i++)
                peaks.push(Math.round(255 * (0.2 + 0.8 * Math.abs(Math.sin(i / 5)))))
            v[k] = { state: "ready", durationMs: clipMs[k] !== undefined ? clipMs[k] : 3000, peaks: peaks }
        }
        voices = v
        bump()
    }
    function voiceInfo(key, rev) {
        return JSON.stringify(voices[key] || { state: "none" })
    }
    function durationOf(key) {
        return voices[key] && voices[key].state === "ready" ? voices[key].durationMs : 0
    }
    function play(key, fromMs) {
        log("play " + key + " " + fromMs)
        if (durationOf(key) === 0)
            return
        playingKey = key
        positionMs = Math.min(fromMs, durationOf(key))
        playing = true
        paused = false
        playError = ""
    }
    function pause() { log("pause"); if (playing) { playing = false; paused = true } }
    function resume() { log("resume"); if (paused) { playing = true; paused = false } }
    function stop() { log("stop"); playing = false; paused = false; playingKey = ""; positionMs = 0 }
    function seek(ms) { log("seek " + ms); if (playingKey !== "") positionMs = Math.max(0, Math.min(ms, durationOf(playingKey))) }
    function setPlaybackSpeed(v) { log("speed " + v); speed = v }
    function poll() {}
    // The clock of the player: a test lets time pass.
    function advance(ms) {
        if (playing) {
            positionMs = positionMs + Math.round(ms * speed)
            if (positionMs >= durationOf(playingKey))
                stop()
        }
        if (recording && !recordPaused) {
            recordMs = recordMs + ms
            recordLevel = 0.5
            if (recordMs >= maxSeconds * 1000) {
                recordMs = maxSeconds * 1000
                recordLimit = true
            }
        }
    }

    // ---- recording
    function canRecord(accountId) { return recordAllowed }
    function maxRecordSeconds() { return maxSeconds }
    function recordStart(accountId) {
        log("record-start " + accountId)
        if (!recordAllowed || recording)
            return
        stop()
        recordError = ""
        recordLimit = false
        recordMs = 0
        recordPaused = false
        recording = true
    }
    function recordSend(accountId, convId) {
        log("record-send " + accountId + " " + convId)
        if (!recording)
            return
        const ms = recordMs
        recording = false
        recordPaused = false
        recordOwner = ""
        recordMs = 0
        recordLevel = 0
        App.mutateMessages(accountId, convId, list => {
            list.push({ id: "v" + Date.now(), sender: App.accountOf(accountId).label, text: "", sentAtMs: Date.now(), fromMe: true,
                        pending: false, failed: false, externalUnlocked: false,
                        attachmentsJson: JSON.stringify([{ id: "vm1", name: "voice-message.ogg", size: 4000, mime: "audio/ogg", kind: "audio", thumb: false }]) })
            return list
        })
        const k = fileKey(accountId, convId, "v", "vm1")
        clipMs[k] = ms
    }
    function recordCancel() {
        log("record-cancel")
        recording = false
        recordPaused = false
        recordOwner = ""
        recordMs = 0
        recordLevel = 0
        recordLimit = false
    }
    function recordPause() {
        log("record-pause")
        if (recording && !recordLimit) {
            recordPaused = true
            recordLevel = 0
        }
    }
    function recordResume() {
        log("record-resume")
        if (recording && recordPaused)
            recordPaused = false
    }
}
