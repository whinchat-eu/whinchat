pragma Singleton
import QtQuick

// Mock of the `Pgp` singleton from docs/gui-contract.md and docs/pgp.md: the keys, the settings and
// what the core asks for. A test sets `view` (the object of `viewJson`); `calls` records what the
// interface asked for. No key, no secret and no network: only invented fingerprints.
QtObject {
    id: root

    property var view: ({
        enabled: true, locked: false, status: "stored",
        config: { keyserverEnabled: false, keyserverUrl: "https://keys.example.invalid", keyserverKind: "vks",
                  wkdEnabled: true, agentLoopback: false, sign: true, ownKey: "" },
        contacts: [], own: [], pending: [], notice: null, prompt: null, busy: false, convs: {}
    })
    readonly property bool enabled: view.enabled === true
    readonly property string viewJson: JSON.stringify(view)
    property var calls: []

    function init() {}
    function note(name, args) {
        calls = calls.concat([{ name: name, args: args }])
    }
    function switchOn(on) { note("switchOn", [on]); view = Object.assign({}, view, { enabled: on }) }
    function importFile(path, kind) { note("importFile", [path, kind]) }
    function importText(text, kind) { note("importText", [text, kind]) }
    function fetchWkd(address) { note("fetchWkd", [address]) }
    function fetchKeyserver(query) { note("fetchKeyserver", [query]) }
    function setTrust(fp, verified) { note("setTrust", [fp, verified]) }
    function removeContact(fp) { note("removeContact", [fp]) }
    function removeOwn(fp) { note("removeOwn", [fp]) }
    function setOwnKey(fp) { note("setOwnKey", [fp]) }
    function resolve(fp, how) { note("resolve", [fp, how]) }
    function setConversation(conv, enabled, recipientsJson, sign) { note("setConversation", [conv, enabled, recipientsJson, sign]) }
    function setSignDefault(on) { note("setSignDefault", [on]) }
    function setAgentLoopback(on) { note("setAgentLoopback", [on]) }
    function setWkd(on) { note("setWkd", [on]) }
    function setKeyserver(enabled, url, kind) { note("setKeyserver", [enabled, url, kind]) }
    function provideSecret(fp, secret) { note("provideSecret", [fp, secret.length]) }
    function useToken(hash) { note("useToken", [hash]) }
    function cancelPrompt() { note("cancelPrompt", []) }
    function dismissNotice() { note("dismissNotice", []) }
    function lockKeys() { note("lockKeys", []) }
    function unlockKeys() { note("unlockKeys", []) }
    function startEmptyList() { note("startEmptyList", []); view = Object.assign({}, view, { status: "stored" }) }

    // ---- key management (docs/keys-and-trust.md); `qr` is what qrJson answers ----
    property string qr: ""
    property string publicText: "-----BEGIN PGP PUBLIC KEY BLOCK-----\nDEMO\n-----END PGP PUBLIC KEY BLOCK-----\n"
    function setTrustLevel(fp, level) { note("setTrustLevel", [fp, level]) }
    function publicKeyText(fp) { note("publicKeyText", [fp]); return publicText }
    function exportPublicFile(fp, path) { note("exportPublicFile", [fp, path]) }
    function generateKey(userId, passphrase, days) { note("generateKey", [userId, passphrase.length, days]) }
    function renewKey(fp, passphrase, days) { note("renewKey", [fp, passphrase.length, days]) }
    function revokeKey(fp, passphrase) { note("revokeKey", [fp, passphrase.length]) }
    function applyRevocation(text) { note("applyRevocation", [text]) }
    function applyRevocationFile(path) { note("applyRevocationFile", [path]) }
    function backupKey(fp, path, passphrase, keyPassphrase) { note("backupKey", [fp, path, passphrase.length, keyPassphrase.length]) }
    function restoreKey(path, passphrase, costAgreed) { note("restoreKey", [path, passphrase.length, costAgreed === true]) }
    // "heavy.age" needs 512 MiB for its key, "huge.age" more than 1 GiB.
    function backupCost(path) { return /heavy\.age$/.test(path) ? 512 : /huge\.age$/.test(path) ? -1 : 0 }
    function qrJson(fp) { return qr }
    function checkPayload(text) { note("checkPayload", [text]) }
    function checkPayloadFile(path) { note("checkPayloadFile", [path]) }
    function seedDemo() { note("seedDemo", []) }
}
