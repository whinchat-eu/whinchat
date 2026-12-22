import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The new dialogs in the real Main.qml (with the mocks of the singletons), operated with real key
// events: Tab never leaves the dialog and passes every control of it, Shift+Tab does the same
// backwards, and Esc closes the dialog that is on top (the form on the key list, then the list).
Item {
    width: 1000; height: 760
    Main { id: win; visible: true }

    readonly property string fpOwn: "0123456789ABCDEF0123456789ABCDEF01234567"
    readonly property string fpBob: "FEDCBA9876543210FEDCBA9876543210FEDCBA98"

    TestCase {
        name: "DialogKeysMain"; when: windowShown

        function key(f, name, extra) {
            return Object.assign({ fingerprint: f, user_ids: [name], emails: [], algorithm: "Ed25519", state: "valid",
                can_encrypt: true, can_sign: true, has_secret: false, trust: "unknown", source: "file", change_pending: false,
                created_ms: 1700000000000, expires_ms: 1800000000000 }, extra || {})
        }
        function activate() {
            win.requestActivate()
            tryVerify(() => win.active, 2000)
        }
        function init() {
            App.language = "en"; App.load("en"); App.init()
            App.setUi("firstStartDone", "true")
            Privacy.locked = false
            Messaging.capsOverride = ({ "corp:alpha": { callAudio: true, callVideo: true, callScreenShare: true, callGroup: false } })
            Pgp.view = { enabled: true, locked: false, status: "stored",
                config: { keyserverEnabled: false, keyserverUrl: "https://keys.example.invalid", keyserverKind: "vks",
                          wkdEnabled: true, agentLoopback: false, sign: true, ownKey: fpOwn },
                contacts: [key(fpBob, "Demo Bob <bob@example.invalid>", { trust: "verified", source: "wkd" })],
                own: [Object.assign(key(fpOwn, "Demo Alice <alice@example.invalid>"), { kind: "software", locked: true, has_secret: true })],
                pending: [], notice: null, prompt: null, busy: false, convs: {} }
            Calls.setCalls([]); Calls.setLog([])
            win.closePopups()
            wait(30)
            activate()
        }
        function cleanup() { win.closePopups() }

        function inside(item, root) {
            for (let p = item; p; p = p.parent)
                if (p === root)
                    return true
            return false
        }
        // Tab (or Shift+Tab) `n` times; the names of the controls that had the focus, in order.
        function tabAround(dialog, n, back) {
            const seen = []
            for (let i = 0; i < n; i++) {
                keyClick(Qt.Key_Tab, back ? Qt.ShiftModifier : Qt.NoModifier)
                const f = win.activeFocusItem
                verify(f !== null, "focus after Tab " + i)
                verify(inside(f, dialog.contentItem) || inside(f, dialog), "the focus left the dialog at Tab " + i + ": " + f)
                const name = f.text || f.tip || f.objectName || String(f)
                if (seen.indexOf(name) < 0)
                    seen.push(name)
            }
            return seen
        }

        function test_tab_stays_in_the_help_and_esc_closes_it() {
            keyClick(Qt.Key_F1)
            tryVerify(() => win.helpItem.visible)
            const seen = tabAround(win.helpItem, 12, false)
            verify(seen.length >= 3, "the help has controls: " + seen)
            tabAround(win.helpItem, 12, true)
            keyClick(Qt.Key_Escape)
            tryVerify(() => !win.helpItem.visible)
        }
        function test_tab_stays_in_the_key_list_and_esc_closes_the_form_first_then_the_list() {
            win.openKeys()
            tryVerify(() => win.keysViewItem.opened)
            const seen = tabAround(win.keysViewItem, 30, false)
            verify(seen.indexOf("New key…") >= 0, "the key list reaches its buttons: " + seen)
            tabAround(win.keysViewItem, 30, true)
            win.keysViewItem.form.ask("generate", "")
            tryVerify(() => win.keysViewItem.form.opened)
            tabAround(win.keysViewItem.form, 20, false)
            keyClick(Qt.Key_Escape)
            tryVerify(() => !win.keysViewItem.form.opened)
            verify(win.keysViewItem.opened, "the list stays")
            keyClick(Qt.Key_Escape)
            tryVerify(() => !win.keysViewItem.opened)
        }
    }
}
