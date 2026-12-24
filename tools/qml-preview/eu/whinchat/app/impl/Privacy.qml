pragma Singleton
import QtQuick

// Mock of the `Privacy` singleton from docs/gui-contract.md: the panic lock, its passphrase and
// the link cleaner. The real cleaning is in core/tracker.rs; this one knows `utm_*` only.
QtObject {
    id: root

    property bool locked: false
    property int revision: 0
    property var view: ({ hasPassphrase: false, retryInMs: 0, unlockError: "", passphraseResult: "",
                          rotationResult: "", keyRotationAvailable: false, panicShortcut: "Ctrl+Alt+L",
                          wipeCacheOnLock: false, wipeDraftsOnLock: false, rotateOnUnlock: false, disconnectOnLock: false,
                          stripTracking: true, stripDisplay: false,
                          trackerParams: ["utm_*", "fbclid", "gclid"], trackerIsDefault: true })
    readonly property string viewJson: JSON.stringify(view)
    readonly property string panicShortcut: view.panicShortcut
    // what the tests look at
    property var calls: []
    property string passphrase: ""

    function init() {}
    function touch() { view = JSON.parse(JSON.stringify(view)); revision++ }
    function panicLock() { calls.push("panicLock"); locked = true }
    function unlock(p) {
        calls.push("unlock")
        if (view.hasPassphrase && p !== passphrase) {
            view.unlockError = "wrong"
            touch()
            return
        }
        view.unlockError = ""
        touch()
        locked = false
    }
    function setPassphrase(current, next) {
        if (view.hasPassphrase && current !== passphrase) {
            view.passphraseResult = "wrong"
        } else {
            passphrase = next
            view.hasPassphrase = next !== ""
            view.passphraseResult = next === "" ? "removed" : "set"
        }
        touch()
    }
    function setFlag(name, on) { view[name] = on; touch() }
    function setShortcut(seq) { view.panicShortcut = seq; touch() }
    function setTrackerParams(json) { view.trackerParams = JSON.parse(json); view.trackerIsDefault = false; touch() }
    function resetTrackerParams() { view.trackerParams = ["utm_*", "fbclid", "gclid"]; view.trackerIsDefault = true; touch() }
    function refresh() { touch() }
    function cleanLink(url) {
        if (!view.stripTracking)
            return JSON.stringify({ url: url, removed: 0, unwrapped: false, changed: false })
        const cut = url.replace(/([?&])utm_[a-z]+=[^&#]*&?/g, "$1").replace(/[?&]$/, "")
        return JSON.stringify({ url: cut, removed: cut === url ? 0 : 1, unwrapped: false, changed: cut !== url })
    }
    function displayHtml(html, rev) { return html }
}
