pragma Singleton
import QtQuick

// Mock of the `CrashReports` singleton (docs/gui-contract.md, "Crash reports"). Nothing is
// written or sent. `calls` records what the page asked for, `sent` the texts "send" posted.
QtObject {
    id: root

    property bool allowed: true
    property bool keepLocal: false
    property bool includeHosts: false
    property string uploadUrl: ""
    property int retentionDays: 14
    property var reports: []
    property var calls: []
    property var sent: []
    property string phase: "idle"
    property string openId: ""
    property var optional: ({ stack: true, log_tail: true, states: true, hosts: false })

    readonly property string settingsJson: JSON.stringify({
        allowed: allowed, keepLocal: keepLocal, includeHosts: includeHosts, uploadUrl: uploadUrl,
        uploadHost: hostOf(uploadUrl), retentionDays: retentionDays, count: reports.length })
    readonly property string reportsJson: JSON.stringify(reports)
    property string reviewJson: JSON.stringify({ open: false })

    function init() {}
    function setQtVersion(v) {}
    function hostOf(url) {
        const m = /^https:\/\/([^\/?#:]+)/i.exec(url || "")
        return m ? m[1].toLowerCase() : ""
    }
    function fields() {
        const f = (key, value, opt) => ({ key: key, value: value, optional: opt, included: !opt || optional[key] === true })
        return [
            f("component", "gui", false), f("kind", "panic", false), f("version", "0.1.0", false),
            f("panic_location", "crates/whinchat-gui/src/main.rs:10", false),
            f("stack", "main\nrun", true), f("log_tail", "WARN example: failed", true),
            f("states", "accounts: 1\nconnected: 1", true), f("hosts", "chat.example.invalid", true)]
    }
    function text() {
        return JSON.stringify(fields().filter(x => x.included).map(x => x.key))
    }
    function publish() {
        if (openId === "") {
            reviewJson = JSON.stringify({ open: false })
            return
        }
        reviewJson = JSON.stringify({
            open: true, id: openId, fields: fields(), text: text(), phase: phase, error: "",
            uploadHost: hostOf(uploadUrl), canSend: allowed && hostOf(uploadUrl) !== "" && phase !== "sending" })
    }
    function setKeepLocal(on) { calls.push("keepLocal:" + on); keepLocal = on }
    function setIncludeHosts(on) { calls.push("includeHosts:" + on); includeHosts = on }
    function setRetentionDays(d) { calls.push("retention:" + d); retentionDays = d }
    function setUploadUrl(t) {
        calls.push("url:" + t)
        if (t === "") { uploadUrl = ""; return "" }
        if (!/^https:\/\//i.test(t)) return "https"
        uploadUrl = t
        return ""
    }
    function openReview(id) {
        calls.push("open:" + id)
        if (!allowed) return false
        openId = id
        phase = "idle"
        publish()
        return true
    }
    function closeReview() { calls.push("close"); openId = ""; publish() }
    function setField(key, on) {
        calls.push("field:" + key + ":" + on)
        const o = Object.assign({}, optional)
        o[key] = on
        optional = o
        phase = "idle"
        publish()
    }
    function reviewText() { return text() }
    function saveReview(path) { calls.push("save:" + path); return true }
    function send() {
        calls.push("send")
        sent.push(text())
        phase = "sent"
        publish()
    }
    function deleteReport(id) {
        calls.push("delete:" + id)
        reports = reports.filter(r => r.id !== id)
        if (openId === id) { openId = ""; publish() }
    }
    function deleteAll() { calls.push("deleteAll"); reports = []; openId = ""; publish() }
    function reset() {
        allowed = true; keepLocal = false; includeHosts = false; uploadUrl = ""; retentionDays = 14
        reports = []; calls = []; sent = []; phase = "idle"; openId = ""
        optional = ({ stack: true, log_tail: true, states: true, hosts: false })
        publish()
    }
}
