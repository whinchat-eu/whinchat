pragma Singleton
import QtQuick

// Mock of the `Ai` singleton from docs/gui-contract.md (the local translation and summary).
// Everything is off until a test sets `translationOn` / `summaryOn`; `calls` records what the
// interface asked for. `translationsOverride` and `summaryOverride` replace the shown objects.
QtObject {
    id: root

    property bool allowed: true
    property bool translationOn: false
    property bool summaryOn: false
    property string engine: "ready"
    property var models: [{ id: "en-de", from: "en", to: "de", version: "1", licence: "CC0-1.0", host: "models.example.invalid",
        size: 1000, files: [{ name: "model.bin", sha256: "ab".repeat(32), size: 1000 }], installed: false, bytes: 0, progress: null, error: "" }]
    property var auto: []
    property var translationsOverride: ({})
    property var summaryOverride: ({ stage: "idle", prepared: null, text: "", error: "" })
    property string summaryUrl: ""
    property bool allowLan: false
    property bool tokenSet: false
    property string endpointError: ""
    property var calls: []

    readonly property string stateJson: JSON.stringify({
        allowed: allowed, installable: true, languages: ["en", "de", "fr"],
        translation: { enabled: translationOn, target: "", engine: engine, usageBytes: 0, models: models, auto: auto },
        summary: { enabled: summaryOn, url: summaryUrl, allowLan: allowLan, model: "", tokenSet: tokenSet,
            endpointError: endpointError, maxMessages: 500, maxChars: 24000 }
    })
    readonly property string translationsJson: JSON.stringify(translationsOverride)
    readonly property string summaryJson: JSON.stringify(summaryOverride)

    function log(call) { calls = calls.concat([call]) }
    function init() {}
    function refresh() { log(["refresh"]) }
    function setTranslationEnabled(on) { log(["setTranslationEnabled", on]); translationOn = on }
    function setTarget(code) { log(["setTarget", code]) }
    function setAuto(account, conv, on) { log(["setAuto", account, conv, on]) }
    function translate(account, conv, message, source, automatic) { log(["translate", account, conv, message, source, automatic]) }
    function clearTranslation(key) { log(["clearTranslation", key]) }
    function downloadModel(id) { log(["downloadModel", id]) }
    function cancelDownload(id) { log(["cancelDownload", id]) }
    function deleteModel(id) { log(["deleteModel", id]) }
    function setSummaryEnabled(on) { log(["setSummaryEnabled", on]); summaryOn = on }
    function setSummaryServer(url, lan, model) { log(["setSummaryServer", url, lan, model]) }
    function setSummaryToken(token) { log(["setSummaryToken"]) }
    function clearSummaryToken() { log(["clearSummaryToken"]) }
    function prepareSummary(account, conv, mode, count, sinceMs) { log(["prepareSummary", account, conv, mode, count]) }
    function runSummary() { log(["runSummary"]) }
    function cancelSummary() { log(["cancelSummary"]) }
    function closeSummary() { log(["closeSummary"]) }
}
