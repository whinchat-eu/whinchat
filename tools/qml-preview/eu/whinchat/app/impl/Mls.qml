pragma Singleton
import QtQuick

// Mock of the `Mls` singleton (docs/mls.md, bridge/mls.rs): the view of the shown conversations'
// sessions. A test sets `view`; `calls` records what the interface asked for.
QtObject {
    id: root

    property var view: ({ enabled: false, rule: "free", status: "stored", convs: {} })
    readonly property bool enabled: view.enabled === true
    readonly property string viewJson: JSON.stringify(view)
    property var calls: []
    property string codeAnswer: "match"

    function init() {}
    function note(name, args) {
        calls = calls.concat([{ name: name, args: args }])
    }
    function switchOn(on) { note("switchOn", [on]); view = Object.assign({}, view, { enabled: on }) }
    function act(account, conversation, action) { note("act", [account, conversation, action]) }
    function setVerified(key, verified) { note("setVerified", [key, verified]) }
    function checkCode(key, text) { note("checkCode", [key, text]); return codeAnswer }
    function qrJson(key) { return JSON.stringify({ rows: ["1111111", "1000001", "1011101", "1011101", "1011101", "1000001", "1111111"] }) }
    function forgetUnreadable() { note("forgetUnreadable", []) }
}
