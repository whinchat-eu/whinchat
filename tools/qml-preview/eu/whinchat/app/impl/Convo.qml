pragma Singleton
import QtQuick

// Mock of the `Convo` singleton from docs/gui-contract.md: the "@ me" list, pinned messages, the
// thread panel and polls, in memory. It follows the core where the interface depends on it
// (groups newest first, items newest first, a mention is unseen while it is newer than the mark of
// its conversation or account, quiet conversations are listed but do not count in the badge).
// `calls` records what the interface asked for; a test fills `mentionList` (entries
// {accountId, convId, messageId, sender, snippet, sentAtMs}) and `quietConvs` ("account|conv").
QtObject {
    id: root

    property int stamp: 1
    property var calls: []
    property var mentionList: []
    property var quietConvs: []
    property var seenAccounts: ({})
    property var seenConvs: ({})
    property bool mentionsOpened: false
    // The pins by "account|conversation", oldest first (entries {id, sender, preview, sentAtMs}).
    property var pinsMap: ({})
    readonly property string pinnedJson: { stamp; return JSON.stringify(pinsMap) }
    property string threadJson: ""

    readonly property int revision: stamp
    readonly property string mentionsJson: { stamp; return mentionsOpened ? groups() : "[]" }
    readonly property int mentionsCount: {
        stamp
        return mentionList.filter(e => unseen(e) && quietConvs.indexOf(e.accountId + "|" + e.convId) < 0).length
    }

    function log(call) { calls = calls.concat([call]) }
    function touch() { stamp += 1 }
    function init() {}

    function unseen(e) {
        const a = seenAccounts[e.accountId] || 0
        const c = seenConvs[e.accountId + "|" + e.convId] || 0
        return e.sentAtMs > Math.max(a, c)
    }
    function groups() {
        const by = {}
        const order = []
        const sorted = mentionList.slice().sort((x, y) => y.sentAtMs - x.sentAtMs)
        for (const e of sorted) {
            const k = e.accountId + "|" + e.convId
            if (!by[k]) {
                const acc = App.accountOf ? App.accountOf(e.accountId) : null
                by[k] = { accountId: e.accountId, accountName: acc ? acc.label : "", accountColor: acc ? acc.color : "",
                          accountAbbr: acc ? acc.abbr : "", convId: e.convId, title: e.title || ("Chat " + e.convId),
                          quiet: quietConvs.indexOf(k) >= 0, unseen: 0, latestMs: e.sentAtMs, items: [] }
                order.push(by[k])
            }
            const u = unseen(e)
            by[k].items.push({ messageId: e.messageId, sender: e.sender, snippet: e.snippet, sentAtMs: e.sentAtMs, unseen: u })
            if (u)
                by[k].unseen += 1
        }
        return JSON.stringify(order)
    }

    function mentionsOpen() { log({ op: "mentionsOpen" }); mentionsOpened = true; touch() }
    function mentionsClose() { log({ op: "mentionsClose" }); mentionsOpened = false; touch() }
    function mentionsSeen(account, convId) {
        log({ op: "mentionsSeen", account: account, conv: convId })
        const now = Date.now()
        const accounts = Object.assign({}, seenAccounts)
        const convs = Object.assign({}, seenConvs)
        if (convId !== "")
            convs[account + "|" + convId] = now
        else if (account !== "")
            accounts[account] = now
        else
            for (const e of mentionList)
                accounts[e.accountId] = now
        seenAccounts = accounts
        seenConvs = convs
        touch()
    }
    // A test adds a mention as the core would after an incoming message.
    function addMention(e) { mentionList = mentionList.concat([e]); touch() }

    // Like the core: the list of the conversation changes, the bar follows.
    function pin(account, convId, message) {
        log({ op: "pin", account: account, conv: convId, message: message })
        const k = account + "|" + convId
        const map = Object.assign({}, pinsMap)
        map[k] = (map[k] || []).filter(p => p.id !== message).concat([{ id: message, sender: "Demo", preview: "pinned " + message, sentAtMs: Date.now() }])
        pinsMap = map
        touch()
    }
    function unpin(account, convId, message) {
        log({ op: "unpin", account: account, conv: convId, message: message })
        const k = account + "|" + convId
        const map = Object.assign({}, pinsMap)
        map[k] = (map[k] || []).filter(p => p.id !== message)
        pinsMap = map
        touch()
    }
    function pinsLoad(account, convId) { log({ op: "pinsLoad", account: account, conv: convId }) }
    function threadOpen(account, convId, rootId) { log({ op: "threadOpen", account: account, conv: convId, root: rootId }) }
    function threadClose() { log({ op: "threadClose" }); threadJson = "" }
    function sendInThread(account, convId, rootId, text, picked) {
        log({ op: "sendInThread", account: account, conv: convId, root: rootId, text: text, picked: picked })
    }
    function pollCreate(account, convId, question, optionsJson, multiple) {
        log({ op: "pollCreate", account: account, conv: convId, question: question, options: JSON.parse(optionsJson), multiple: multiple })
    }
    function pollVote(account, convId, message, optionsJson) {
        log({ op: "pollVote", account: account, conv: convId, message: message, options: JSON.parse(optionsJson) })
    }
    function pollClose(account, convId, message) { log({ op: "pollClose", account: account, conv: convId, message: message }) }
}
