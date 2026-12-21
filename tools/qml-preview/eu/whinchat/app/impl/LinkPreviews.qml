pragma Singleton
import QtQuick

// Mock of the `LinkPreviews` singleton (docs/gui-contract.md, "Link previews"): the master switch
// and the previews that a click asked for. Nothing is fetched. `calls` records the requests;
// `results` maps a link to the JSON object `stateJson` should answer (default: idle, host of the link).
QtObject {
    id: root

    property bool enabled: true
    property int revision: 0
    property var calls: []
    property var results: ({})

    function init() {}
    function hostOf(url) {
        const m = /^https:\/\/([^\/?#:]+)/i.exec(url || "")
        return m ? m[1].toLowerCase() : ""
    }
    function stateJson(url, rev) {
        if (!enabled)
            return JSON.stringify({ state: "off", host: "" })
        if (results[url] !== undefined)
            return JSON.stringify(results[url])
        const h = hostOf(url)
        return JSON.stringify(h === "" ? { state: "none", host: "" } : { state: "idle", host: h })
    }
    function request(url) {
        calls.push(url)
        const r = Object.assign({}, results)
        r[url] = { state: "loading", host: hostOf(url) }
        results = r
        revision++
    }
    function dismiss(url) {
        const r = Object.assign({}, results)
        delete r[url]
        results = r
        revision++
    }
    function setEnabled(on) {
        enabled = on
        revision++
    }
    function reset() {
        enabled = true
        calls = []
        results = ({})
        revision++
    }
}
