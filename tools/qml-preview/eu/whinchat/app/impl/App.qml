pragma Singleton
import QtQuick
import "Ftl.js" as Ftl
import "Store.js" as Store

// (in impl/ so the module directory does not import its own singletons: no cycle)
// Mock of the `App` singleton from docs/gui-contract.md, with invented data. The
// list models live in the sibling singletons and read their rows from Store.js.
// Texts come from the real locales/<lang>/gui.ftl (needs QML_XHR_ALLOW_FILE_READ=1,
// run.sh sets it); presence-* and core-* names stand in for the core's own texts.
QtObject {
    id: root

    // --- scalars of the contract
    property bool signedIn: true
    property string connection: "connected"
    property bool busy: false
    property string errorText: ""
    // JSON {title, next, detail} of the error shown (core/errinfo.rs), "" for none
    property string errorInfo: ""
    // the setup assistant of the first start was finished or skipped; the mock is an old profile
    property bool firstStartDone: true
    property string language: "en"
    property string theme: "system"
    property string accent: ""
    property int revision: 0
    property string signInState: "idle"
    property string signInUrl: ""
    property string signInCode: ""
    property string signInBackend: ""
    // The input a "step" sign-in (Telegram) asks for: phone, code or password.
    property string signInStep: ""
    // JSON {hint, resendAt}: what the step adds (the password's hint, when a code can be asked for again).
    property string signInInfo: ""
    // The device verification the dialog shows (docs/gui-contract.md).
    property string verifyJson: JSON.stringify({ state: "idle", account: "", with: "", emojis: [], reason: "", error: "" })
    // The people of a conversation and the key backup of an account (docs/gui-contract.md).
    property string membersJson: JSON.stringify({ state: "idle", account: "", conversation: "", members: [], error: "" })
    property string keyBackupJson: JSON.stringify({ state: "idle", account: "", working: "", keyWaiting: false, restored: false, error: "" })
    // Matrix spaces and the single sign-on the typed server offers (docs/gui-contract.md).
    property string spacesJson: JSON.stringify({ available: false, current: "", spaces: [], rooms: { state: "closed", account: "", space: "", items: [], error: "" } })
    property string ssoJson: JSON.stringify({ state: "idle", server: "", providers: [] })
    property string lastAddedAccount: ""
    readonly property string backendsJson: JSON.stringify([
        { id: "corp", needsServer: false, needsPassword: false, kinds: ["work", "personal"] },
        { id: "talk", needsServer: true, needsPassword: false, kinds: [] },
        { id: "matrix", needsServer: true, needsPassword: true, kinds: [] },
        { id: "telegram", needsServer: false, needsPassword: false, stepwise: true, experimental: true, kinds: [] }])
    property string currentArea: ""
    property int allUnread: 0
    property string currentKey: ""
    property string currentAccountId: ""
    property string currentConvId: ""
    property string currentTitle: ""
    property bool requireQuantumSafe: false
    property bool loadExternalOnClick: true
    property bool notificationHideContent: false
    property bool callsHideIp: false
    property string dataSheetAccount: ""
    property string screenshotSpec: ""
    // Settings export and import, placeholders, update check (docs/gui-contract.md)
    property string backupJson: JSON.stringify({ state: "idle", error: "", file: "", counts: { added: 0, changed: 0, removed: 0 },
                                                 policyRefused: 0, items: [], canUndo: false })
    property string placeholdersJson: "[]"
    // Message cache and search (docs/gui-contract.md): JSON, the message to scroll to
    property string searchJson: ""
    // Conversation pages and the title search (docs/gui-contract.md): `moreConvs` holds what the
    // mock's "service" has and the list has not loaded yet; a test fills it.
    property var moreConvs: []
    readonly property bool conversationsMore: moreConvs.length > 0
    property string convSearchJson: ""
    property int loadMoreCalls: 0
    property string serverQuery: ""
    property string cacheJson: JSON.stringify({ available: true, building: false, indexed: 0, retentions: ["off", "1h", "1d", "7d", "30d", "90d", "1y", "forever"], accounts: [] })
    property string jumpMessage: ""
    property bool checkUpdates: false
    // Organisation policy, support bundle, network settings (docs/gui-contract.md)
    property string policyJson: JSON.stringify({ present: false, active: false, files: [], warnings: [], locked: ({}), rules: [] })
    property string supportJson: ""
    property string netJson: JSON.stringify({ mode: "system", url: "", user: "", noProxy: "", hasPassword: false, ca: [], error: "", systemProxy: "" })
    property var proxyCalls: []
    property var caCalls: []
    property var supportCalls: []
    function setProxy(mode, url, user, password, noProxy) { proxyCalls.push([mode, url, user, password, noProxy]) }
    function addCaFile(path) { caCalls.push(["add", path]) }
    function removeCa(fp) { caCalls.push(["remove", fp]) }
    function writeSupportBundle(folder, includeHosts) { supportCalls.push([folder, includeHosts]) }
    // Plugins (EXPERIMENTAL): the mock keeps its own list and mimics the core's rules
    property bool pluginsEnabled: false
    property var pluginList: []
    property string pluginsJson: JSON.stringify({ available: true, plugins: [], problems: [] })
    property string updateVersion: ""
    property string updateUrl: ""
    // display and input choices (setUi); motionReduced is what follows from reducedMotion and the desktop
    property int fontScale: 100
    property bool compact: false
    property bool formatBar: true
    property bool showAbbr: false
    property bool split: false
    property int splitRatio: 50
    property string sendMode: "enter"
    property string reducedMotion: "system"
    property bool systemReducedMotion: false
    readonly property bool motionReduced: reducedMotion === "on" || (reducedMotion === "system" && systemReducedMotion)
    // the second pane of the split view: JSON as in the contract, "" for none
    property string second: ""
    property int focusedPane: 0
    property string secondKey: ""
    // upward scroll (loadOlder): chunks of the mock history that can still be loaded
    property int olderLeft: 0
    property bool currentLoadingOlder: false
    readonly property bool currentHasOlder: { stamp; return olderLeft > 0 && currentKey !== "" }

    // --- derived from the selected conversation's account
    property int stamp: 0   // bumped by refresh(): accounts are changed in place
    readonly property var cur: { stamp; const a = accountOf(currentAccountId); return a ? Object.assign({}, a) : null }
    readonly property string currentAccountName: cur ? cur.label : ""
    readonly property string currentAccountColor: cur ? cur.color : ""
    readonly property string currentAccountAbbr: cur ? cur.abbr : ""
    readonly property string currentAccountState: cur ? cur.state : ""
    // the helper process of the selected account ("" when the backend runs inside the app)
    readonly property string currentProcessState: cur ? cur.processState : ""
    readonly property string currentProcessText: cur ? cur.processText : ""
    property string currentLevel: "unknown"
    readonly property bool currentCapCalendar: cur ? cur.capCalendar : false
    readonly property bool currentCapCalls: cur ? cur.capCalls : false
    readonly property bool currentCapReactions: cur ? cur.capReactions : false
    readonly property bool currentCapAttachments: cur ? cur.capAttachments : false
    readonly property bool currentCapReadReceipts: cur ? cur.capReadReceipts : false
    readonly property bool currentCapTypingIndicator: cur ? cur.capTypingIndicator : false
    readonly property bool currentCapPresence: cur ? cur.capPresence : false
    readonly property bool currentCapLinkPreviews: cur ? cur.capLinkPreviews : false
    readonly property string presence: { stamp; return cur ? cur.presence : (accounts.length > 0 ? accounts[0].presence : "unknown") }

    // --- mock state
    property var texts: ({})
    property var accounts: []
    property var areas: []
    property var convs: []
    property var history: ({})
    property var unlocked: ({})
    property var sheets: ({})
    property var traffic: []
    property int nextId: 1

    readonly property var core: ({
        en: { "presence-available": "Available", "presence-busy": "Busy", "presence-dnd": "Do not disturb",
              "presence-away": "Away", "presence-brb": "Be right back", "presence-offline": "Offline",
              "presence-unknown": "Unknown",
              "error-insecure-connection": "The connection is not protected, so it was not made.",
              "core-area-suggest-work": "Work", "core-area-suggest-private": "Private" },
        de: { "presence-available": "Verfügbar", "presence-busy": "Beschäftigt", "presence-dnd": "Bitte nicht stören",
              "presence-away": "Abwesend", "presence-brb": "Bin gleich zurück", "presence-offline": "Offline",
              "presence-unknown": "Unbekannt",
              "error-insecure-connection": "Die Verbindung ist nicht geschützt und wurde deshalb nicht aufgebaut.",
              "core-area-suggest-work": "Arbeit", "core-area-suggest-private": "Privat" },
        fr: { "presence-available": "Disponible", "presence-busy": "Occupé", "presence-dnd": "Ne pas déranger",
              "presence-away": "Absent", "presence-brb": "De retour dans un instant", "presence-offline": "Hors ligne",
              "presence-unknown": "Inconnu",
              "error-insecure-connection": "Cette connexion n'est pas protégée, elle a donc été bloquée.",
              "core-area-suggest-work": "Travail", "core-area-suggest-private": "Privé" }
    })

    function load(lang) {
        const x = new XMLHttpRequest()
        x.open("GET", Qt.resolvedUrl("../../../../../../crates/whinchat-gui/locales/" + lang + "/gui.ftl"), false)
        x.send()
        if (x.responseText === "")
            console.warn("mock App: cannot read gui.ftl; set QML_XHR_ALLOW_FILE_READ=1")
        texts = Object.assign(Ftl.parse(x.responseText), core[lang])
    }
    // The built-in theme file as the core hands it over (needs QML_XHR_ALLOW_FILE_READ=1).
    function themeJson(id) {
        const x = new XMLHttpRequest()
        x.open("GET", Qt.resolvedUrl("../../../../../../crates/whinchat-gui/qml/themes/" + id + ".json"), false)
        x.send()
        return x.responseText
    }
    function tr(key, rev) { return Ftl.format(texts, key, {}) }
    function versionText() { return "0.1.0-alpha.1 (preview)" }
    function whatsNew() { return JSON.stringify(["A first item of the list.", "A second item of the list."]) }
    // The manual (core/manual.rs): three small sections; a query of two letters or more marks its hits.
    function manual(query, markBg, markFg) {
        const src = [
            { title: "User manual", blocks: ["A short guide.", "Press F1 for the help."] },
            { title: "Calls", blocks: ["Calls are new.", "The ring sound can be switched off.", "A call reconnects after a new network."] },
            { title: "Keys and trust", blocks: ["Compare a fingerprint with the owner."] }
        ]
        const q = String(query).trim().toLowerCase()
        const mark = t => {
            if (q.length < 2) return { html: t, hits: 0 }
            let html = "", hits = 0, i = 0
            const low = t.toLowerCase()
            for (;;) {
                const at = low.indexOf(q, i)
                if (at < 0) break
                html += t.slice(i, at) + '<span style="background-color:' + markBg + '">' + t.slice(at, at + q.length) + "</span>"
                i = at + q.length
                hits++
            }
            return { html: html + t.slice(i), hits: hits }
        }
        return JSON.stringify(src.map(s => {
            const head = mark(s.title)
            const blocks = s.blocks.map(b => { const m = mark(b); return { html: m.html, plain: b, hits: m.hits } })
            return { title: s.title, head: head.html, hits: head.hits + blocks.reduce((n, b) => n + b.hits, 0), blocks: blocks }
        }))
    }
    function trArgs(key, argsJson, rev) { return Ftl.format(texts, key, JSON.parse(argsJson)) }

    function minutesAgo(m) { return Date.now() - m * 60000 }
    function accountOf(id) { return accounts.find(a => a.accountId === id) || null }

    // --- demo data
    function account(id, backend, name, kind, area, color, abbr, level, extra) {
        return Object.assign({
            accountId: id, backend: backend, name: name, label: name, color: color, abbr: abbr, areaId: area,
            kind: kind, state: "connected", errorText: "", presence: "available", level: level, unread: 0,
            allowUnprotected: false, readReceipts: true, typingIndicator: true, syncOut: false, syncIn: false,
            capCalendar: true, capCalls: true, capReactions: true, capAttachments: true, capReadReceipts: true,
            capTypingIndicator: true, capPresence: true, capLinkPreviews: true, capVerification: false, capKeyBackup: false, callsPrivatePeers: false,
            processState: "", processText: "", processTip: "", processRestarts: 0, sandboxSummary: ""
        }, extra || {})
    }
    function conv(acc, id, title, kind, preview, ago, unread, muted, level) {
        return { accountId: acc, convId: id, key: acc + "|" + id, title: title, kind: kind, preview: preview,
                 lastActivityMs: minutesAgo(ago), unread: unread, muted: muted, markedUnread: false, level: level || "" }
    }
    function seed() {
        accounts = [
            account("corp:alpha", "corp", "Demo Alpha", "work", "w", "#3A6593", "DA", "quantum", { presence: "available" }),
            account("corp:beta", "corp", "Demo Beta", "personal", "p", "#C2570C", "DB", "encrypted", { presence: "away" }),
            account("talk:gamma", "talk", "Demo Gamma", "personal", "p", "#1E7D4F", "DG", "unprotected",
                    { allowUnprotected: true, capCalendar: false, capCalls: false, capReactions: false,
                      capLinkPreviews: false, presence: "busy" }),
            account("talk:delta", "talk", "Demo Delta", "personal", "", "#8A3B9E", "DD", "unprotected",
                    { state: "blocked", errorText: tr("error-insecure-connection"), capCalendar: false, capCalls: false })
        ]
        areas = [
            { areaId: "w", name: tr("core-area-suggest-work"), unread: 0, accountCount: 1 },
            { areaId: "p", name: tr("core-area-suggest-private"), unread: 0, accountCount: 2 }
        ]
        convs = [
            conv("corp:alpha", "c1", "Demo Zeta", "direct", "See you at the demo tomorrow", 4, 2, false, "quantum"),
            conv("corp:alpha", "c2", "Team Delta", "group", "Delta: The build is green again", 50, 0, false, "e2e"),
            conv("corp:alpha", "c3", "general (Demo Org)", "channel", "Epsilon: Lunch at noon?", 200, 14, true),
            conv("corp:beta", "c4", "Demo Eta", "direct", "Thanks, that helps a lot", 30, 120, false),
            conv("corp:beta", "c5", tr("conversation-notes"), "notes", "Shopping list", 5000, 0, false),
            conv("talk:gamma", "c6", "Demo Theta with a rather long conversation title that must be cut",
                 "direct", "A very long preview line that will not fit into the list row of the sidebar", 20000, 0, false),
            conv("talk:gamma", "c7", "Garden club", "group", "Iota: Who brings the cake?", 90, 3, false)
        ]
        const t = (m, sender, text, mine, extra) => Object.assign(
            { id: "m" + m + sender.length + text.length, sender: sender, text: text, sentAtMs: minutesAgo(m), fromMe: mine,
              pending: false, failed: false, externalUnlocked: false }, extra || {})
        history = {
            "corp:alpha|c1": [
                t(1500, "Demo Zeta", "Hello! Did you see the new layout?", false),
                t(1490, "Demo Alpha", "Yes, it looks calm and clear.", true),
                t(20, "Demo Zeta", "Good. A longer message follows so that the bubble has to wrap onto several lines and we can check the maximum width of a bubble on wide screens.", false),
                t(19, "Demo Zeta", "One more.", false),
                t(10, "Demo Alpha", "Great, thanks!", true),
                t(8, "Demo Zeta", "A picture from the demo: https://images.example.invalid/demo/layout.png", false),
                t(6, "Demo Zeta", "And the page: https://news.example.invalid/articles/launch", false),
                t(5, "Demo Alpha", "Sending this right now", true, { pending: true }),
                t(4, "Demo Alpha", "This one did not arrive", true, { failed: true }),
                t(4, "Demo Zeta", "See you at the demo tomorrow", false)
            ],
            "corp:alpha|c2": [ t(60, "Demo Delta", "The build is green again", false), t(50, "Demo Alpha", "Nice.", true),
                t(40, "Demo Delta", "**Release notes** are on [the project page](https://example.invalid/notes), see `docs/notes.md`.", false,
                  { id: "rich1", reactionsJson: JSON.stringify([{ emoji: "\u{1F44D}", count: 2, mine: true }, { emoji: "\u{1F606}", count: 1, mine: false }]) }),
                t(35, "Demo Alpha", "Thanks, I will read it.", true,
                  { id: "reply1", replyJson: JSON.stringify({ id: "rich1", sender: "Demo Delta", preview: "Release notes are on the project page" }) }),
                t(30, "Demo Delta", "The sketch and the logs.", false,
                  { id: "files1", attachmentsJson: JSON.stringify([
                      { id: "a1", name: "harbour-sketch.png", size: 48213, mime: "image/png", kind: "image", thumb: true },
                      { id: "a2", name: "build-logs.zip", size: 3145728, mime: "application/zip", kind: "other", thumb: false }]) }),
                t(25, "Demo Alpha", "This line was changed.", true, { id: "edited1", edited: true }),
                t(20, "Demo Delta", "", false, { id: "gone1", deleted: true }) ],
            "corp:alpha|c3": [],
            "corp:beta|c4": [ t(1700, "Demo Eta", "Thanks, that helps a lot", false) ],
            "corp:beta|c5": [ t(5000, "Demo Beta", "Shopping list", true) ],
            "corp:beta|c6": [],
            "talk:gamma|c7": [ t(90, "Demo Iota", "Who brings the cake?", false) ]
        }
        const tf = (m, acc, host, feature, cat, out, inn) => ({ seq: nextId++, timeMs: minutesAgo(m), host: host,
            feature: feature, category: cat, bytesOut: out, bytesIn: inn, accountId: acc,
            accountLabel: accountOf(acc).label, accountColor: accountOf(acc).color })
        traffic = [
            tf(1, "corp:alpha", "chat.example.invalid", "messages", "messages", 1400, 52000),
            tf(3, "corp:alpha", "presence.example.invalid", "presence", "presence", 380, 1200),
            tf(7, "corp:beta", "chat.example.invalid", "messages", "messages", 900, 8200),
            tf(12, "talk:gamma", "cloud.example.invalid", "link-previews", "metadata", 450, 31000),
            tf(30, "corp:alpha", "files.example.invalid", "files", "files", 120, 2400000),
            tf(95, "corp:alpha", "calendar.example.invalid", "calendar", "calendar", 200, 14000),
            tf(300, "corp:beta", "contacts.example.invalid", "contacts", "contacts", 150, 6800),
            tf(1300, "talk:gamma", "gifs.example.invalid", "gifs", "metadata", 250, 540000)
        ].sort((a, b) => b.timeMs - a.timeMs)
        sheets = {}
        for (const a of accounts)
            sheets[a.accountId] = sheetFor(a)
        currentArea = ""
        currentKey = ""
        currentAccountId = ""
        currentConvId = ""
        currentTitle = ""
        currentLevel = "unknown"
        secondKey = ""
        second = ""
        focusedPane = 0
        unlocked = {}
        lastAddedAccount = ""
        refresh()
    }
    function sheetFor(a) {
        const row = (feature, hosts, cats, third, optional, enabled) => ({ feature: feature, hosts: hosts,
            categories: cats, thirdParty: third, optional: optional, enabled: enabled })
        const host = a.backend === "corp" ? "chat.example.invalid" : "cloud.example.invalid"
        const rows = [
            row("account", host, "account", false, false, true),
            row("messages", host + ", media.example.invalid", "messages,metadata", false, false, true),
            row("contacts", host, "contacts", false, false, true),
            row("presence", host, "presence", false, true, a.capPresence),
            row("files", "files.example.invalid", "files", false, false, true),
            row("link-previews", "preview.example.invalid", "metadata", true, true, a.capLinkPreviews),
            row("gifs", "gifs.example.invalid", "metadata", true, true, true)
        ]
        if (a.capCalendar)
            rows.splice(4, 0, row("calendar", "calendar.example.invalid", "calendar", false, false, true))
        return rows
    }

    // Recomputes every list and total from the accounts, areas and conversations.
    function refresh() {
        for (const a of accounts)
            a.unread = convs.filter(c => c.accountId === a.accountId && !c.muted).reduce((n, c) => n + c.unread, 0)
        for (const ar of areas) {
            const ids = accounts.filter(a => a.areaId === ar.areaId)
            ar.accountCount = ids.length
            ar.unread = ids.reduce((n, a) => n + a.unread, 0)
        }
        allUnread = accounts.reduce((n, a) => n + a.unread, 0)
        signedIn = accounts.length > 0
        Store.data.accounts = accounts.map(a => Object.assign({}, a))
        Store.data.areas = areas.map(a => Object.assign({}, a))
        const shown = convs.filter(c => {
            const a = accountOf(c.accountId)
            return a && a.state !== "blocked" && (currentArea === "" || a.areaId === currentArea)
        }).sort((x, y) => y.lastActivityMs - x.lastActivityMs).map(c => {
            const a = accountOf(c.accountId)
            return Object.assign({}, c, { accountColor: a.color, accountAbbr: a.abbr, accountName: a.label,
                                          level: c.level || a.level,
                                          stale: a.processState !== "" && a.processState !== "running" })
        })
        Store.data.conversations = shown
        Store.data.traffic = traffic
        Store.publish("accounts")
        Store.publish("areas")
        Store.publish("conversations")
        Store.publish("traffic")
        const sec = convs.find(c => c.key === secondKey)
        const sa = sec ? accountOf(sec.accountId) : null
        second = sec ? JSON.stringify({ key: sec.key, accountId: sec.accountId, convId: sec.convId, title: sec.title,
            accountName: sa.label, accountColor: sa.color, accountAbbr: sa.abbr, accountState: sa.state,
            level: sec.level || sa.level, capLinkPreviews: sa.capLinkPreviews,
            processState: sa.processState, processText: sa.processText, hasOlder: false, loadingOlder: false }) : ""
        const sel = convs.find(c => c.key === currentKey)
        currentLevel = sel ? (sel.level || accountOf(sel.accountId).level) : "unknown"
        stamp++
    }
    // The rich text the core would make of `text`, simplified: escapes, **b**, *i*, `code`,
    // [label](url) and bare http(s) addresses.
    function htmlOf(text) {
        const esc = t => t.split("&").join("&amp;").split("<").join("&lt;").split(">").join("&gt;").split('"').join("&quot;")
        let h = esc(text)
        h = h.replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, '<a href="$2">$1</a>')
        h = h.replace(/(^|\s)(https?:\/\/[^\s<]+)/g, '$1<a href="$2">$2</a>')
        h = h.replace(/\*\*([^*]+)\*\*/g, "<b>$1</b>").replace(/\*([^*]+)\*/g, "<i>$1</i>").replace(/`([^`]+)`/g, "<tt>$1</tt>")
        return h.split("\n").join("<br>")
    }
    function plainOf(text) {
        return text.replace(/\[([^\]]+)\]\(https?:\/\/[^\s)]+\)/g, "$1").replace(/\*\*([^*]+)\*\*/g, "$1").replace(/\*([^*]+)\*/g, "$1").replace(/`([^`]+)`/g, "$1")
    }
    function isVoice(a) {
        const mime = (a.mime || "").toLowerCase()
        const name = (a.name || "").toLowerCase()
        return a.kind === "audio" && (mime.startsWith("audio/ogg") || mime.startsWith("audio/opus")
            || name.endsWith(".ogg") || name.endsWith(".opus") || name.endsWith(".oga"))
    }
    // A row with every role of the model of docs/gui-contract.md.
    function rowOf(m, unlockedNow) {
        const row = Object.assign({ edited: false, deleted: false, replyJson: "", reactionsJson: "[]",
                                    attachmentsJson: "[]", mentionsJson: "[]", convoJson: "" }, m, { externalUnlocked: unlockedNow })
        // The core marks voice messages (audio in Ogg) for the voice card (docs/media.md).
        row.attachmentsJson = JSON.stringify(JSON.parse(row.attachmentsJson || "[]").map(a => Object.assign({ voice: isVoice(a) }, a)))
        row.html = m.html !== undefined ? m.html : htmlOf(m.text || "")
        row.plain = plainOf(m.text || "")
        return row
    }
    function rowsOf(key) {
        return (history[key] || []).map(m => rowOf(m, !!unlocked[key + "|" + m.id]))
    }
    // Changes the messages of a conversation: `fn` gets a copy of the list and returns the new one.
    function mutateMessages(accountId, convId, fn) {
        const key = accountId + "|" + convId
        history[key] = fn((history[key] || []).slice())
        showMessages()
    }
    function showMessages() {
        Store.data.messages = rowsOf(currentKey)
        Store.data.messages2 = rowsOf(secondKey)
        Store.publish("messages")
        Store.publish("messages2")
    }

    function init() {
        load(language)
        seed()
    }

    // --- sign-in and accounts
    function beginSignIn(backendId, kind, browser, server) {
        signInBackend = backendId
        signInUrl = backendId === "talk" ? "https://" + (server || "cloud.example.invalid") + "/index.php/login/v2/flow/demo"
                                         : "https://example.invalid/device-login"
        signInCode = browser ? "" : "K7QX-2MPD"
        signInState = browser ? "browser" : "waiting"
    }
    // The mock keeps what the form handed over, to let a test check it (a real
    // core never stores the password).
    property var lastPasswordSignIn: null
    function beginPasswordSignIn(backendId, server, user, password) {
        signInBackend = backendId
        lastPasswordSignIn = { backend: backendId, server: server, user: user, password: password }
        signInState = "idle"
    }
    // What the form handed over, in order, to let a test check it (a real core never stores it).
    property var stepInputs: []
    // A stepwise sign-in: phone number, code, then a password (the mock's account has one).
    function beginStepwiseSignIn(backendId) {
        signInBackend = backendId
        stepInputs = []
        signInStep = "phone"
        signInInfo = ""
        signInState = "step"
    }
    function continueSignIn(input) {
        stepInputs = stepInputs.concat([input])
        if (signInStep === "phone") {
            signInInfo = JSON.stringify({ hint: "", resendAt: Date.now() + 60000 })
            signInStep = "code"
        } else if (signInStep === "code" && input === "resend") {
            signInInfo = JSON.stringify({ hint: "", resendAt: Date.now() + 60000 })
        } else if (signInStep === "code") {
            signInInfo = JSON.stringify({ hint: "your first pet", resendAt: 0 })
            signInStep = "password"
        } else
            completeSignIn("")
    }
    function completeSignIn(address) {
        const id = "corp:new" + nextId++
        accounts = accounts.concat([account(id, signInBackend || "corp", "Demo New", "personal", "", pickColor(accounts.length), "DN",
                                             "encrypted")])
        lastAddedAccount = id
        signInBackend = ""
        signInStep = ""
        signInState = "done"
        refresh()
        signInState = "idle"
    }
    function pickColor(i) { return ["#3A6593", "#1E7D4F", "#C2570C", "#8A3B9E", "#B3261E"][i % 5] }
    function cancelSignIn() { signInBackend = ""; signInStep = ""; signInInfo = ""; signInState = "idle" }

    // --- device verification: the calls a test can follow, and `verifyEmit` plays the service
    property var verifyCalls: []
    function verifyView(state, props) {
        return Object.assign({ state: state, account: "", with: "", emojis: [], reason: "", error: "" }, props || {})
    }
    function verifyEmit(state, props) { verifyJson = JSON.stringify(verifyView(state, props)) }
    // The person the running flow is with; "" for another device of the own account.
    function verifyWith() { return JSON.parse(verifyJson).with || "" }
    function startVerification(accountId) {
        verifyCalls = verifyCalls.concat(["start " + accountId])
        verifyEmit("waiting", { account: accountId })
    }
    function startPersonVerification(accountId, personId) {
        verifyCalls = verifyCalls.concat(["start " + accountId + " " + personId])
        verifyEmit("waiting", { account: accountId, with: personId })
    }
    function acceptVerification(accountId) { verifyCalls = verifyCalls.concat(["accept " + accountId]); verifyEmit("ready", { account: accountId, with: verifyWith() }) }
    function confirmVerification(accountId, matches) {
        verifyCalls = verifyCalls.concat(["confirm " + accountId + " " + matches])
        verifyEmit(matches ? "confirmed" : "cancelled", { account: accountId, with: verifyWith(), reason: matches ? "" : "Mismatch" })
    }
    function cancelVerification(accountId) { verifyCalls = verifyCalls.concat(["cancel " + accountId]); verifyEmit("cancelled", { account: accountId, with: verifyWith() }) }
    function closeVerification() { verifyCalls = verifyCalls.concat(["close"]); verifyEmit("idle") }

    // --- spaces and single sign-on: the calls a test can follow; `spacesEmit` / `ssoEmit` play the core
    property var spaceCalls: []
    function spacesEmit(props) {
        spacesJson = JSON.stringify(Object.assign({ available: true, current: "", spaces: [],
                                                    rooms: { state: "closed", account: "", space: "", items: [], error: "" } }, props || {}))
    }
    function ssoEmit(state, server, providers) {
        ssoJson = JSON.stringify({ state: state, server: server || "", providers: providers || [] })
    }
    function discoverSso(backendId, server) {
        spaceCalls = spaceCalls.concat(["discover " + backendId + " " + server])
        ssoEmit("checking", server)
    }
    function beginSsoSignIn(backendId, server, provider) {
        spaceCalls = spaceCalls.concat(["sso " + backendId + " " + server + " " + provider])
        signInBackend = backendId
        signInUrl = "https://" + server + "/_matrix/client/v3/login/sso/redirect"
        signInCode = ""
        signInState = "waiting"
    }
    function selectSpace(accountId, spaceId) { spaceCalls = spaceCalls.concat(["select " + accountId + " " + spaceId]) }
    function loadSpaceRooms(accountId, spaceId) { spaceCalls = spaceCalls.concat(["rooms " + accountId + " " + spaceId]) }
    function closeSpaceRooms() { spaceCalls = spaceCalls.concat(["rooms-close"]) }
    function joinSpaceRoom(accountId, roomId) { spaceCalls = spaceCalls.concat(["join " + accountId + " " + roomId]) }

    // --- people and key backup: `membersEmit` / `keyBackupEmit` play the service
    property var keyCalls: []
    property string recoveryKeyOnce: ""
    function membersEmit(state, props) {
        membersJson = JSON.stringify(Object.assign({ state: state, account: "", conversation: "", members: [], error: "" }, props || {}))
    }
    function keyBackupEmit(state, props) {
        keyBackupJson = JSON.stringify(Object.assign({ state: state, account: "", working: "", keyWaiting: false, restored: false, error: "" }, props || {}))
    }
    function loadMembers(accountId, convId) {
        keyCalls = keyCalls.concat(["members " + accountId + " " + convId])
        membersEmit("loading", { account: accountId, conversation: convId })
    }
    function closeMembers() { keyCalls = keyCalls.concat(["members-close"]); membersEmit("idle") }
    function refreshKeyBackup(accountId) { keyCalls = keyCalls.concat(["backup-refresh " + accountId]) }
    function enableKeyBackup(accountId) { keyCalls = keyCalls.concat(["backup-enable " + accountId]) }
    function restoreKeyBackup(accountId, key) { keyCalls = keyCalls.concat(["backup-restore " + accountId + " " + key.length]) }
    function closeKeyBackup() { keyCalls = keyCalls.concat(["backup-close"]); recoveryKeyOnce = ""; keyBackupEmit("idle") }
    // The real core hands the key out once; so does the mock.
    function takeRecoveryKey(accountId) {
        keyCalls = keyCalls.concat(["backup-take " + accountId])
        const k = recoveryKeyOnce
        recoveryKeyOnce = ""
        return k
    }
    function signOut(accountId) {
        accounts = accounts.filter(a => a.accountId !== accountId)
        convs = convs.filter(c => c.accountId !== accountId)
        if (currentAccountId === accountId)
            selectConversation("", "")
        refresh()
    }
    function mutate(accountId, props) {
        const a = accountOf(accountId)
        if (a) {
            Object.assign(a, props)
            refresh()
        }
    }
    function renameAccount(accountId, label) { label = label.trim().slice(0, 64); if (label !== "") mutate(accountId, { label: label }) }
    function setAccountColor(accountId, color) { if (/^#[0-9a-fA-F]{6}$/.test(color)) mutate(accountId, { color: color.toLowerCase() }) }
    function setAccountAbbr(accountId, abbr) { abbr = abbr.trim().slice(0, 3).toUpperCase(); if (abbr !== "") mutate(accountId, { abbr: abbr }) }
    function setAccountArea(accountId, areaId) { mutate(accountId, { areaId: areaId }) }
    function setAllowUnprotected(accountId, allowed) {
        mutate(accountId, allowed ? { allowUnprotected: true, state: "connected", errorText: "" } : { allowUnprotected: false })
    }
    function setReadReceipts(accountId, on) { mutate(accountId, { readReceipts: on }) }
    function setCallsPrivatePeers(accountId, on) { mutate(accountId, { callsPrivatePeers: on }) }
    function setTypingIndicator(accountId, on) { mutate(accountId, { typingIndicator: on }) }
    function setPresence(accountId, name) {
        const p = name === "auto" ? "available" : name
        for (const a of accounts)
            if (accountId === "" || a.accountId === accountId)
                a.presence = p
        refresh()
    }

    // --- the helper processes (the real core fills these from the supervisor)
    function processTexts(state, attempt, seconds) {
        const a = { attempt: attempt || 1, seconds: seconds || 4 }
        return state === "starting" || state === "restarting" || state === "failed" || state === "stopped"
            ? trArgs("process-text-" + state, JSON.stringify(a)) : ""
    }
    // Test and screenshot hook: puts the process of an account in a state.
    function setProcess(accountId, state, restarts) {
        const n = restarts === undefined ? (state === "restarting" || state === "failed" ? 3 : 0) : restarts
        mutate(accountId, { processState: state, processText: processTexts(state), processRestarts: n,
                            processTip: state === "" ? "" : trArgs("process-tip", JSON.stringify({ count: n })) })
    }
    function restartProcess(accountId) { setProcess(accountId, "starting"); setProcess(accountId, "running", 0) }
    // Upward scroll: puts `older` older mock messages before the first one.
    function loadOlder(accountId, convId) {
        const key = accountId + "|" + convId
        if (olderLeft <= 0 || (key !== currentKey && key !== secondKey))
            return
        const list = history[key] || []
        const n = Math.min(olderLeft, 12)
        const first = list.length > 0 ? list[0].sentAtMs : Date.now()
        const more = []
        for (let i = n; i >= 1; --i)
            more.push({ id: "old" + olderLeft + "-" + i, sender: "Demo Zeta", text: "An older message, number " + (olderLeft - n + i),
                        sentAtMs: first - i * 60000, fromMe: false, pending: false, failed: false, externalUnlocked: false })
        history[key] = more.concat(list)
        olderLeft -= n
        stamp++
        showMessages()
    }

    function setSyncOut(accountId, on) { mutate(accountId, { syncOut: on }) }
    function setSyncIn(accountId, on) { mutate(accountId, { syncIn: on }) }

    // --- settings export and import (a canned file: a path ending in "bad.json" is refused, one
    // ending in ".age" is an encrypted file whose passphrase is "correct horse battery staple")
    property var pending: null
    property string pendingAge: ""
    property int pendingCost: 0
    property var importSections: ({ settings: true, areas: true, accounts: true })
    readonly property string demoPassphrase: "correct horse battery staple"
    function backupView(state, error, file, plan, encrypted) {
        const all = plan ? plan.items : []
        const items = all.filter(i => importSections[i.group] !== false)
        const n = c => items.filter(i => i.change === c).length
        const sections = ["settings", "areas", "accounts"].map(g => ({ name: g, on: importSections[g] !== false,
                                                                      changes: all.filter(i => i.group === g).length }))
        backupJson = JSON.stringify({ seq: ++backupSeq, state: state, error: error, file: file, costMib: pendingCost,
            counts: { added: n("added"), changed: n("changed"), removed: n("removed") },
            policyRefused: plan ? plan.policyRefused : 0, items: items, canUndo: canUndo,
            facts: plan ? { encrypted: encrypted === true, fileVersion: 1, currentVersion: 1,
                            unknown: plan.unknown || 0, unknownNames: plan.unknownNames || [], sections: sections } : null })
    }
    property int backupSeq: 0
    property bool canUndo: false
    function fileName(path) { return path.split("/").pop() }
    function passphraseStrength(text) {
        const n = String(text).length
        if (n === 0) return 0
        if (n < 12) return 1
        const kinds = [/[a-z]/, /[A-Z]/, /[0-9]/, /[^a-zA-Z0-9]/].filter(r => r.test(text)).length
        return (n >= 20 || kinds >= 4) ? 3 : 2
    }
    function exportSettings(path) {
        backupView(path.charAt(0) === "/" ? "exported" : "failed", path.charAt(0) === "/" ? "" : "write", fileName(path), null)
    }
    function exportSettingsEncrypted(path, passphrase) {
        if (path.charAt(0) !== "/")
            return backupView("failed", "write", fileName(path), null)
        if (passphraseStrength(passphrase) < 2)
            return backupView("failed", "weak-passphrase", fileName(path), null)
        backupView("exported-encrypted", "", fileName(path), null)
    }
    function previewImport(path) {
        pending = null
        pendingAge = ""
        pendingCost = 0
        importSections = { settings: true, areas: true, accounts: true }
        if (/bad\.json$/.test(path))
            return backupView("failed", "not-ours", fileName(path), null)
        // "heavy.age" needs 512 MiB for its key (the dialog asks), "huge.age" more than 1 GiB.
        if (/huge\.age$/.test(path))
            return backupView("failed", "work-factor", fileName(path), null)
        if (/\.age$/.test(path)) {
            pendingAge = path
            pendingCost = /heavy\.age$/.test(path) ? 512 : 0
            return backupView("passphrase", "", fileName(path), null)
        }
        openPreview(path, false)
    }
    function openPreview(path, encrypted) {
        pending = { policyRefused: 1, unknown: 1, unknownNames: ["file.futureThing"], items: [
            { group: "settings", name: "theme", change: "changed", from: "system", to: "dark", fields: "" },
            { group: "settings", name: "load-external-on-click", change: "changed", from: "true", to: "false", fields: "" },
            { group: "areas", name: "Garden", change: "added", from: "", to: "Garden", fields: "" },
            { group: "areas", name: "Private", change: "removed", from: "Private", to: "", fields: "" },
            { group: "accounts", name: accounts.length > 0 ? accounts[0].label : "Work", change: "changed", from: "", to: "", fields: "label,color,sync" },
            { group: "accounts", name: "Elsewhere", change: "added", from: "", to: "", fields: "new" } ] }
        pendingEncrypted = encrypted
        backupView("preview", "", fileName(path), pending, encrypted)
    }
    property bool pendingEncrypted: false
    property bool lastCostAgreed: false
    function importPassphrase(passphrase, costAgreed) {
        lastCostAgreed = costAgreed === true
        if (pendingAge === "")
            return
        if (pendingCost > 0 && !lastCostAgreed) {
            pendingAge = ""
            return backupView("failed", "work-factor", "", null)
        }
        if (passphrase !== demoPassphrase)
            return backupView("passphrase", "wrong-passphrase", fileName(pendingAge), null)
        const path = pendingAge
        pendingAge = ""
        pendingCost = 0
        openPreview(path, true)
    }
    function setImportSection(name, on) {
        if (!pending || ["settings", "areas", "accounts"].indexOf(name) < 0)
            return
        const next = Object.assign({}, importSections)
        next[name] = on
        importSections = next
        backupView("preview", "", backupJson ? JSON.parse(backupJson).file : "", pending, pendingEncrypted)
    }
    function applyImport() {
        if (!pending)
            return
        if (!importSections.settings && !importSections.areas && !importSections.accounts)
            return backupView("failed", "nothing-selected", backupJson ? JSON.parse(backupJson).file : "", null)
        const plan = pending
        pending = null
        canUndo = true
        if (importSections.settings)
            theme = "dark"
        if (importSections.accounts)
            placeholdersJson = JSON.stringify([{ id: "talk:ph-demo", backend: "talk", label: "Elsewhere", color: "#8A3B9E", abbr: "EW",
                                                  server: "cloud.example.invalid", area: "" }])
        backupView("applied", "", backupJson ? JSON.parse(backupJson).file : "", plan)
    }
    function cancelImport() { pending = null; pendingAge = ""; pendingCost = 0; backupView("idle", "", "", null) }
    function undoImport() {
        theme = "system"
        placeholdersJson = "[]"
        canUndo = false
        backupView("undone", "", "", null)
    }
    function signInAs(accountId) { adopt = accountId }
    property string adopt: ""
    function removePlaceholder(accountId) { placeholdersJson = "[]" }
    function setCheckUpdates(on) {
        checkUpdates = on
        updateVersion = on ? "0.2.0" : ""
        updateUrl = on ? "https://github.com/whinchat-eu/whinchat/releases/tag/v0.2.0" : ""
        const r = (sheets["app"] || [])[0]
        if (r)
            r.enabled = on
    }
    function dismissUpdate() { updateVersion = "" }

    // --- plugins
    function publishPlugins() {
        pluginsJson = JSON.stringify({ available: true, plugins: pluginsEnabled ? pluginList : [], problems: [] })
    }
    function setPluginsEnabled(on) { pluginsEnabled = on; publishPlugins() }
    function pluginByName(name) { return pluginList.find(p => p.name === name) || null }
    function setPluginEnabled(name, on) {
        const p = pluginByName(name)
        if (!p) return
        p.enabled = on
        p.state = on ? "idle" : "off"
        publishPlugins()
    }
    function grantPlugin(name, permission, hosts) {
        const p = pluginByName(name)
        if (!p || (permission === "net.http_get" && hosts !== p.hosts.join(",")))
            return
        const d = p.declared.find(x => x.id === permission)
        if (d) d.granted = true
        lastGrant = { name: name, permission: permission, hosts: hosts }
        publishPlugins()
    }
    property var lastGrant: null
    function revokePlugin(name, permission) {
        const p = pluginByName(name)
        const d = p ? p.declared.find(x => x.id === permission) : null
        if (d) d.granted = false
        publishPlugins()
    }
    function testPlugin(name) {
        const p = pluginByName(name)
        if (!p) return
        const ok = p.declared.some(d => d.id === "net.http_get" && d.granted)
        p.test = ok ? { state: "ok", count: 1, first: "Mock cat", error: "" }
                    : { state: "error", count: 0, first: "", error: "plugin failed: net.http_get not granted" }
        p.state = "running"
        publishPlugins()
    }
    function retryPlugin(name) {
        const p = pluginByName(name)
        if (!p) return
        p.state = "idle"; p.reason = ""; p.retryIn = null
        publishPlugins()
    }
    function rescanPlugins() { publishPlugins() }

    // --- areas
    function createArea(name) {
        name = name.trim().slice(0, 48)
        if (name === "")
            return ""
        const id = "area" + nextId++
        areas = areas.concat([{ areaId: id, name: name, unread: 0, accountCount: 0 }])
        refresh()
        return id
    }
    function renameArea(areaId, name) {
        name = name.trim().slice(0, 48)
        const ar = areas.find(x => x.areaId === areaId)
        if (ar && name !== "") {
            ar.name = name
            refresh()
        }
    }
    function deleteArea(areaId) {
        areas = areas.filter(x => x.areaId !== areaId)
        for (const a of accounts)
            if (a.areaId === areaId)
                a.areaId = ""
        if (currentArea === areaId)
            currentArea = ""
        refresh()
    }
    function selectArea(areaId) { currentArea = areaId; refresh() }

    // --- conversations
    function selectConversation(accountId, convId) {
        const c = convs.find(x => x.accountId === accountId && x.convId === convId)
        currentKey = c ? c.key : ""
        currentAccountId = c ? accountId : ""
        currentConvId = c ? convId : ""
        currentTitle = c ? c.title : ""
        if (c)
            c.unread = 0
        if (c && c.key === secondKey)
            secondKey = ""
        focusedPane = 0
        refresh()
        showMessages()
    }
    // The conversation shown in a pane, or null: a draft only goes to a conversation that is shown.
    function shownConv(accountId, convId) {
        const key = accountId + "|" + convId
        return key === currentKey || key === secondKey ? convs.find(c => c.key === key) : null
    }
    function selectSecond(accountId, convId) {
        const c = convs.find(x => x.accountId === accountId && x.convId === convId)
        if (!c || c.key === currentKey) {
            if (convId === "") {
                secondKey = ""
                second = ""
                focusedPane = 0
                showMessages()
            }
            return
        }
        secondKey = c.key
        c.unread = 0
        focusedPane = 1
        refresh()
        showMessages()
    }
    function focusPane(n) {
        focusedPane = n === 1 && secondKey !== "" ? 1 : 0
        const c = convs.find(x => x.key === (focusedPane === 1 ? secondKey : currentKey))
        if (c && c.unread > 0) {
            c.unread = 0
            refresh()
        }
    }
    function setUi(key, value) {
        const num = (v, lo, hi) => Math.max(lo, Math.min(hi, parseInt(v)))
        switch (key) {
        case "fontScale": fontScale = num(value, 80, 200); break
        case "splitRatio": splitRatio = num(value, 25, 75); break
        case "compact": compact = value === "true"; break
        case "formatBar": formatBar = value === "true"; break
        case "firstStartDone": firstStartDone = value === "true"; break
        case "showAbbr": showAbbr = value === "true"; break
        case "split": split = value === "true"; break
        case "sendMode": if (value === "enter" || value === "ctrl-enter") sendMode = value; break
        case "reducedMotion": if (["system", "on", "off"].indexOf(value) >= 0) reducedMotion = value; break
        }
    }
    function sendMessage(accountId, convId, text) {
        if (!shownConv(accountId, convId))
            return
        const key = accountId + "|" + convId
        const list = (history[key] || []).slice()
        list.push({ id: "n" + list.length, sender: accountOf(accountId).label, text: text, sentAtMs: Date.now(), fromMe: true,
                    pending: true, failed: false, externalUnlocked: false })
        history[key] = list
        showMessages()
        settle.restart()
    }
    property Timer settle: Timer {
        interval: 900
        onTriggered: {
            for (const k of [root.currentKey, root.secondKey])
                root.history[k] = (root.history[k] || []).map(m => Object.assign({}, m, { pending: false }))
            root.showMessages()
        }
    }
    function unlockExternal(accountId, convId, messageId) {
        unlocked[accountId + "|" + convId + "|" + messageId] = true
        showMessages()
    }
    function externalContentAllowed(accountId, convId, messageId) {
        return !loadExternalOnClick || !!unlocked[accountId + "|" + convId + "|" + messageId]
    }

    // --- security and privacy
    function securityDetails(accountId, convId) {
        const a = accountOf(accountId)
        if (!a)
            return "{}"
        const c = convs.find(x => x.accountId === accountId && x.convId === convId)
        const level = c && c.level ? c.level : a.level
        const policy = { allowUnprotected: a.allowUnprotected, requireQuantumSafe: requireQuantumSafe }
        const base = { accountId: accountId, convId: convId, level: level, known: true, policy: policy }
        const host = a.backend === "corp" ? "chat.example.invalid" : "cloud.example.invalid"
        if (a.accountId === "talk:delta")
            return JSON.stringify(Object.assign(base, { level: "unknown", known: false, transport: null, e2e: null }))
        switch (level) {
        case "quantum":
            return JSON.stringify(Object.assign(base, {
                transport: { secure: true, tlsVersion: "TLS 1.3", keyExchange: "X25519MLKEM768", postQuantum: true, host: host },
                e2e: { enabled: true, method: "MLS with a post-quantum cipher suite", postQuantum: true, verification: "verified" } }))
        case "e2e":
            return JSON.stringify(Object.assign(base, {
                transport: { secure: true, tlsVersion: "TLS 1.3", keyExchange: "X25519", postQuantum: false, host: host },
                e2e: { enabled: true, method: null, postQuantum: false, verification: "unverified" } }))
        case "encrypted":
            return JSON.stringify(Object.assign(base, {
                transport: { secure: true, tlsVersion: "TLS 1.3", keyExchange: "X25519MLKEM768", postQuantum: true, host: host },
                e2e: { enabled: false, method: null, postQuantum: false, verification: "notApplicable" } }))
        default:
            return JSON.stringify(Object.assign(base, {
                transport: { secure: false, tlsVersion: null, keyExchange: null, postQuantum: false, host: host },
                e2e: { enabled: false, method: null, postQuantum: false, verification: "notApplicable" } }))
        }
    }
    function setRequireQuantumSafe(on) { requireQuantumSafe = on }
    function setLoadExternalOnClick(on) { loadExternalOnClick = on; showMessages() }
    function setNotificationHideContent(on) { notificationHideContent = on }
    function setCallsHideIp(on) { callsHideIp = on }
    function loadDataSheet(accountId) {
        if (accountId === "app" && !sheets["app"])
            sheets["app"] = [{ feature: "updates", hosts: "api.github.com", categories: "metadata", thirdParty: true,
                               optional: true, enabled: checkUpdates }]
        dataSheetAccount = accountId
        Store.data.datasheet = (sheets[accountId] || []).map(r => Object.assign({}, r))
        Store.publish("datasheet")
    }
    function setFeatureEnabled(accountId, feature, enabled) {
        if (accountId === "app" && feature === "updates") {
            setCheckUpdates(enabled)
            loadDataSheet("app")
            return
        }
        const r = (sheets[accountId] || []).find(x => x.feature === feature)
        if (r && r.optional) {
            r.enabled = enabled
            loadDataSheet(accountId)
        }
    }
    function clearTrafficLog() { traffic = []; refresh() }
    function deleteAllLocalData() {
        accounts = []
        areas = []
        convs = []
        selectConversation("", "")
        refresh()
    }

    // --- message cache and search (a plain substring search over the mock history)
    function search(query, filtersJson) {
        convSearch(query, false)
        const q = String(query).trim().toLowerCase()
        if (q.length < 3) {
            searchJson = ""
            return
        }
        const f = (filtersJson ? JSON.parse(filtersJson) : {})
        const hits = []
        for (const key in history) {
            const c = convs.find(x => x.key === key)
            if (!c || (f.accounts && f.accounts.length > 0 && f.accounts.indexOf(c.accountId) < 0))
                continue
            if (f.conversation && (f.conversation.accountId !== c.accountId || f.conversation.convId !== c.convId))
                continue
            for (const m of history[key]) {
                if (m.text.toLowerCase().indexOf(q) < 0)
                    continue
                if (f.fromMs > 0 && m.sentAtMs < f.fromMs)
                    continue
                if (f.toMs > 0 && m.sentAtMs > f.toMs)
                    continue
                if (f.fromMs > 0 && f.toMs > 0 && f.fromMs > f.toMs)
                    continue
                const files = m.attachments || []
                if (f.hasAttachment && files.length === 0)
                    continue
                if (f.attachmentKind && !files.some(n => attachKindOf(n) === f.attachmentKind))
                    continue
                if (f.people && f.people.length > 0
                        && !f.people.some(p => p.accountId === c.accountId && p.person === (m.senderId || ("name:" + m.sender.toLowerCase()))))
                    continue
                const a = accountOf(c.accountId)
                hits.push({ accountId: c.accountId, accountName: a.label, accountColor: a.color, accountAbbr: a.abbr,
                            convId: c.convId, convTitle: c.title, messageId: String(m.id), sender: m.sender,
                            sentAtMs: m.sentAtMs, fromMe: m.fromMe === true, snippet: m.text })
            }
        }
        searchJson = JSON.stringify({ query: q, building: false, total: hits.length, hits: hits.slice(0, 50) })
    }
    function attachKindOf(name) {
        const ext = String(name).split(".").pop().toLowerCase()
        const kinds = { png: "image", jpg: "image", gif: "image", mp3: "audio", ogg: "audio", mp4: "video",
                        pdf: "document", txt: "document", zip: "archive" }
        return kinds[ext] || "other"
    }
    // The people of the mock history, for the person filter: [{ id, name, messages, merged, idents }].
    function searchWho(query, accountsJson) {
        const q = String(query).trim().toLowerCase()
        const only = accountsJson ? JSON.parse(accountsJson) : []
        const seen = {}
        for (const key in history) {
            const c = convs.find(x => x.key === key)
            if (!c || (only.length > 0 && only.indexOf(c.accountId) < 0))
                continue
            for (const m of history[key]) {
                const person = m.senderId || ("name:" + m.sender.toLowerCase())
                const id = c.accountId + "|" + person
                if (!seen[id]) {
                    const a = accountOf(c.accountId) || { label: "", color: "", abbr: "" }
                    seen[id] = { id: id, name: m.sender, messages: 0, merged: false,
                                 idents: [{ accountId: c.accountId, person: person, accountName: a.label,
                                            accountColor: a.color, accountAbbr: a.abbr }] }
                }
                seen[id].messages += 1
            }
        }
        return JSON.stringify(Object.values(seen).filter(p => q === "" || p.name.toLowerCase().indexOf(q) >= 0)
            .sort((a, b) => b.messages - a.messages))
    }
    function clearSearch() {
        searchJson = ""
        convSearchJson = ""
    }
    function loadMoreConversations() {
        loadMoreCalls += 1
        setConversations((Store.data.conversations || []).concat(moreConvs.slice(0, 50)))
        moreConvs = moreConvs.slice(50)
    }
    // The loaded titles at once; `server` also the not loaded ones (marked `fromServer`).
    function convSearch(query, server) {
        const q = String(query).trim().toLowerCase()
        if (q.length < 3) {
            convSearchJson = ""
            return
        }
        const hit = (c, found) => ({ key: c.key, accountId: c.accountId, convId: c.convId, title: c.title,
                                     kind: c.kind, accountName: c.accountName, accountColor: c.accountColor,
                                     accountAbbr: c.accountAbbr, fromServer: found })
        const loaded = Store.data.conversations || []
        const hits = loaded.filter(c => c.title.toLowerCase().indexOf(q) >= 0).slice(0, 8).map(c => hit(c, false))
        if (server) {
            serverQuery = q
            const found = moreConvs.filter(c => c.title.toLowerCase().indexOf(q) >= 0)
            setConversations(loaded.concat(found))
            moreConvs = moreConvs.filter(c => found.indexOf(c) < 0)
            hits.unshift(...found.map(c => hit(c, true)))
        }
        convSearchJson = JSON.stringify({ query: q, running: false, server: true, asked: server === true, hits: hits })
    }
    function searchConversationsOnServer(query) { convSearch(query, true) }
    function openMessage(accountId, convId, messageId) {
        selectConversation(accountId, convId)
        jumpMessage = messageId
    }
    function clearJump() { jumpMessage = "" }
    function refreshCache() {}
    function setCacheRetention(accountId, retention) {
        const c = JSON.parse(cacheJson)
        const e = c.accounts.find(x => x.accountId === accountId)
        if (e)
            e.retention = retention
        else
            c.accounts.push({ accountId: accountId, retention: retention, state: retention === "off" ? "off" : "ok", bytes: 0, messages: 0 })
        cacheJson = JSON.stringify(c)
    }
    function clearCache(accountId) {
        const c = JSON.parse(cacheJson)
        const e = c.accounts.find(x => x.accountId === accountId)
        if (e) {
            e.bytes = 0
            e.messages = 0
        }
        cacheJson = JSON.stringify(c)
    }
    function rotateLocalKeys() {
        const c = JSON.parse(cacheJson)
        c.rotation = "ok"
        cacheJson = JSON.stringify(c)
    }
    function clearAllCaches() {
        const c = JSON.parse(cacheJson)
        for (const e of c.accounts) {
            e.bytes = 0
            e.messages = 0
        }
        cacheJson = JSON.stringify(c)
    }

    // --- helpers for tests and screenshots (not part of the contract)
    // Replaces the merged conversation list with these rows (already merged, newest first).
    function setConversations(rows) {
        Store.data.conversations = rows
        Store.publish("conversations")
    }
    function setMessages(rows) {
        Store.data.messages = rows
        Store.publish("messages")
    }

    // --- misc
    function setLanguage(code) { language = code; load(code); revision++ }
    function setTheme(name) { theme = name }
    function setAccent(color) { accent = color }
    function clearError() { errorText = ""; errorInfo = "" }
}
