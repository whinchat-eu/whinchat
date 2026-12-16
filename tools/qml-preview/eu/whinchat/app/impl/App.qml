pragma Singleton
import QtQuick
import "Ftl.js" as Ftl

// (in impl/ so the module directory does not import its own singletons: no cycle)
// Mock of the `App` singleton from docs/gui-contract.md, with invented data.
// Texts come from the real locales/<lang>/gui.ftl (needs QML_XHR_ALLOW_FILE_READ=1,
// run.sh sets it); presence-* names stand in for the core's own texts.
QtObject {
    id: root

    property bool signedIn: true
    property string accountsJson: "[]"
    property string conversationsJson: "[]"
    property string messagesJson: "[]"
    property string currentConversation: ""
    property string currentTitle: ""
    property string presence: "available"
    property string connection: "connected"
    property string signInState: "idle"
    property string signInUrl: ""
    property string signInCode: ""
    property string errorText: ""
    property string language: "en"
    property string theme: "system"
    property int revision: 0
    property bool busy: false

    property var texts: ({})
    property var accounts: []
    property var conversations: []
    property var history: ({})

    readonly property var core: ({
        en: { "presence-available": "Available", "presence-busy": "Busy", "presence-dnd": "Do not disturb",
              "presence-away": "Away", "presence-brb": "Be right back", "presence-offline": "Offline",
              "presence-unknown": "Unknown" },
        de: { "presence-available": "Verfügbar", "presence-busy": "Beschäftigt", "presence-dnd": "Bitte nicht stören",
              "presence-away": "Abwesend", "presence-brb": "Bin gleich zurück", "presence-offline": "Offline",
              "presence-unknown": "Unbekannt" }
    })

    function load(lang) {
        const x = new XMLHttpRequest()
        x.open("GET", Qt.resolvedUrl("../../../../../../crates/whinchat-gui/locales/" + lang + "/gui.ftl"), false)
        x.send()
        if (x.responseText === "")
            console.warn("mock App: cannot read gui.ftl; set QML_XHR_ALLOW_FILE_READ=1")
        texts = Object.assign(Ftl.parse(x.responseText), core[lang])
    }
    function tr(key, rev) { return Ftl.format(texts, key, {}) }
    function trArgs(key, argsJson, rev) { return Ftl.format(texts, key, JSON.parse(argsJson)) }

    function minutesAgo(m) { return Date.now() - m * 60000 }

    function seed() {
        accounts = [
            { id: "a1", backend: "demo", name: "Demo Alpha", kind: "work", active: true, presence: "available" },
            { id: "a2", backend: "demo", name: "Demo Beta", kind: "personal", active: false, presence: "away" }
        ]
        conversations = [
            { id: "c1", backend: "demo", title: "Demo Gamma", kind: "direct", preview: "See you at the demo tomorrow",
              lastActivityMs: minutesAgo(4), unread: 2, muted: false },
            { id: "c2", backend: "demo", title: "Team Delta", kind: "group", preview: "Delta: The build is green again",
              lastActivityMs: minutesAgo(50), unread: 0, muted: false },
            { id: "c3", backend: "demo", title: "general (Demo Org)", kind: "channel", preview: "Epsilon: Lunch at noon?",
              lastActivityMs: minutesAgo(200), unread: 14, muted: true },
            { id: "c4", backend: "demo", title: "Demo Zeta", kind: "direct", preview: "Thanks, that helps a lot",
              lastActivityMs: minutesAgo(1700), unread: 120, muted: false },
            { id: "c5", backend: "demo", title: "Notes", kind: "notes", preview: "Shopping list",
              lastActivityMs: minutesAgo(5000), unread: 0, muted: false },
            { id: "c6", backend: "demo", title: "Demo Eta with a rather long conversation title that must be cut",
              kind: "direct", preview: "A very long preview line that will not fit into the list row of the sidebar",
              lastActivityMs: minutesAgo(20000), unread: 0, muted: false }
        ]
        const t = (m, sender, text, mine, extra) => Object.assign(
            { id: "m" + m + sender.length + text.length, sender: sender, text: text, sentAtMs: minutesAgo(m), fromMe: mine,
              pending: false, failed: false }, extra || {})
        history = {
            "c1": [
                t(1500, "Demo Gamma", "Hello! Did you see the new layout?", false),
                t(1490, "Demo Alpha", "Yes, it looks calm and clear.", true),
                t(20, "Demo Gamma", "Good. A longer message follows so that the bubble has to wrap onto several lines and we can check the maximum width of a bubble on wide screens.", false),
                t(19, "Demo Gamma", "One more.", false),
                t(10, "Demo Alpha", "Great, thanks!", true),
                t(5, "Demo Alpha", "Sending this right now", true, { pending: true }),
                t(4, "Demo Alpha", "This one did not arrive", true, { failed: true }),
                t(4, "Demo Gamma", "See you at the demo tomorrow", false)
            ],
            "c2": [ t(60, "Demo Delta", "The build is green again", false), t(50, "Demo Alpha", "Nice.", true) ],
            "c3": [],
            "c4": [ t(1700, "Demo Zeta", "Thanks, that helps a lot", false) ],
            "c5": [ t(5000, "Demo Alpha", "Shopping list", true) ],
            "c6": []
        }
        publish()
    }
    function publish() {
        accountsJson = JSON.stringify(accounts)
        conversationsJson = JSON.stringify(conversations)
        signedIn = accounts.length > 0
    }

    function init() {
        load(language)
        seed()
    }
    function beginSignIn(kind, browser) {
        signInUrl = "https://example.invalid/device-login"
        signInCode = browser ? "" : "K7QX-2MPD"
        signInState = browser ? "browser" : "waiting"
    }
    function completeSignIn(address) {
        signInState = "done"
        if (accounts.length === 0) {
            accounts = [{ id: "a1", backend: "demo", name: "Demo Alpha", kind: "work", active: true, presence: "available" }]
            publish()
        }
        signInState = "idle"
    }
    function cancelSignIn() { signInState = "idle" }
    function signOut(id) {
        accounts = accounts.filter(a => a.id !== id)
        publish()
    }
    function selectConversation(id) {
        const c = conversations.find(x => x.id === id)
        currentConversation = id
        currentTitle = c ? c.title : ""
        messagesJson = JSON.stringify(history[id] || [])
        if (c) {
            c.unread = 0
            publish()
        }
    }
    function sendMessage(text) {
        const list = (history[currentConversation] || []).slice()
        list.push({ id: "n" + list.length, sender: "Demo Alpha", text: text, sentAtMs: Date.now(), fromMe: true,
                    pending: true, failed: false })
        history[currentConversation] = list
        messagesJson = JSON.stringify(list)
        settle.restart()
    }
    property Timer settle: Timer {
        interval: 900
        onTriggered: {
            const list = (root.history[root.currentConversation] || []).map(m => Object.assign({}, m, { pending: false }))
            root.history[root.currentConversation] = list
            root.messagesJson = JSON.stringify(list)
        }
    }
    function setPresence(name) { presence = name === "auto" ? "available" : name }
    function setLanguage(code) { language = code; load(code); revision++ }
    function setTheme(name) { theme = name }
    function clearError() { errorText = "" }
}
