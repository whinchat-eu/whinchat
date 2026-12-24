import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "SchedText.js" as Sched

// Message input: Enter sends and Shift+Enter inserts a line break, or with the setting
// `sendMode` `ctrl-enter` Ctrl+Enter sends and Enter breaks the line. The chip inside the
// field names the account the message goes out as. One composer per pane of the split view.
// Besides the text it handles a quote (reply bar), editing an own message, @ mentions with a
// list of people, an emoji picker, the attach button, Markdown shortcuts and the draft of the
// conversation (kept by the core, encrypted).
Rectangle {
    id: root
    property bool active: true
    // The account is not connected: the history is read from the cache and nothing can be sent.
    property bool offline: false
    property string accountId: App.currentAccountId
    property string convId: App.currentConvId
    property string accountName: App.currentAccountName
    property string accountColor: App.currentAccountColor
    property string accountAbbr: App.currentAccountAbbr
    // The account's helper process: only while it runs can something be sent. What was
    // typed stays in the field and goes out once it runs again.
    property string processState: App.currentProcessState
    property string processText: App.currentProcessText
    readonly property bool processOk: processState === "" || processState === "running"
    readonly property bool usable: active && !offline && processOk
    readonly property bool ctrlToSend: App.sendMode === "ctrl-enter"
    readonly property alias input: input
    readonly property alias recorderItem: recorder
    readonly property alias bar: formatBar
    readonly property alias previewBox: previewBox
    readonly property alias note: formatNote
    readonly property alias formatToggle: formatToggle
    // What the backend of the account offers (an entry of Messaging.capsJson), and the files in flight.
    property var caps: ({})
    property var transfers: []
    readonly property bool canAttach: caps.attachments === true && caps.maxAttachmentBytes > 0
    readonly property bool canMention: caps.mentions === true && caps.peopleSearch === true
    // The formatting the service of the conversation shows (an entry of `caps`), and what the
    // text in the field becomes there (`Messaging.formatPreview`).
    readonly property var richText: caps.richText || ({})
    readonly property bool canFormat: Object.keys(richText).some(k => richText[k] === true)
    readonly property bool barShown: canFormat && App.formatBar
    property bool previewOn: false
    property var fmt: ({ html: "", plain: "", lost: [], formatted: false })
    readonly property var lostKinds: fmt.lost || []
    readonly property string lostText: lostKinds.map(l => App.tr("format-kind-" + l.kind.replace("_", "-"), App.revision)).join(", ")
    // The message that is answered ({id, sender, preview}) or edited, and the people picked for the text.
    property var replyInfo: null
    property string editId: ""
    property string stashedText: ""
    property var picked: []
    signal attachRequested
    // Up in an empty field: the window edits the person's last message of the conversation.
    signal editLastRequested
    // The poll button was used (`caps.polls`).
    signal pollRequested
    // "Send later": the text, the picked people and the quoted message go to the dialog.
    signal sendLaterRequested(string text, string pickedJson, string replyId)
    signal scheduledListRequested
    readonly property var plannedHere: Util.parseObject(Scheduler.byConvJson) ? (Util.parseObject(Scheduler.byConvJson)[draftKey] || null) : null
    readonly property string draftKey: accountId + "|" + convId
    property string loadedKey: ""
    property string loadedAccount: ""
    property string loadedConv: ""
    property bool loading: false
    readonly property bool editing: editId !== ""
    readonly property var people: Messaging.peopleQuery === mentionQuery ? Util.parse(Messaging.peopleJson) : []
    // The `@word` before the cursor: its start in the text and the word. "" when there is none.
    property string mentionQuery: ""
    property int mentionStart: -1
    property int mentionIndex: 0
    readonly property bool mentionOpen: canMention && usable && mentionStart >= 0 && people.length > 0

    function focusInput() {
        input.forceActiveFocus()
    }
    function send() {
        const t = input.text.trim()
        if (t === "" || !usable)
            return
        const people = JSON.stringify(picked.filter(p => t.indexOf(p.label) >= 0))
        if (editing) {
            Messaging.editMessage(accountId, convId, editId, t, people)
            cancelEdit()
            return
        }
        Messaging.sendMessage(accountId, convId, t, replyInfo ? replyInfo.id : "", people)
        replyInfo = null
        picked = []
        loading = true
        input.clear()
        loading = false
        Messaging.saveDraft(accountId, convId, "", "[]", "")
    }
    // The message was kept for later: the field is empty again, as after a send.
    function scheduledNow() {
        replyInfo = null
        picked = []
        loading = true
        input.clear()
        loading = false
        Messaging.saveDraft(accountId, convId, "", "[]", "")
    }
    function sendLater() {
        if (!usable || editing)
            return
        const t = input.text.trim()
        const people = JSON.stringify(picked.filter(p => t.indexOf(p.label) >= 0))
        sendLaterRequested(t, people, replyInfo ? replyInfo.id : "")
    }
    function startReply(info) {
        if (editing)
            cancelEdit()
        replyInfo = info
        focusInput()
    }
    function startEdit(id, text, people) {
        // A save still waiting would otherwise fire during the edit and keep the edited text as the draft.
        flushPending()
        if (!editing)
            stashedText = input.text
        replyInfo = null
        editId = id
        picked = people
        setText(text)
        focusInput()
    }
    function cancelEdit() {
        editId = ""
        picked = []
        setText(stashedText)
        stashedText = ""
    }
    function cancelBar() {
        if (editing)
            cancelEdit()
        else
            replyInfo = null
        focusInput()
    }
    function setText(t) {
        loading = true
        input.text = t
        input.cursorPosition = input.length
        loading = false
    }
    // The draft of the shown conversation goes to the core, and the one of the new one comes back.
    function swapDraft() {
        if (loadedKey !== "" && !editing)
            Messaging.saveDraft(loadedAccount, loadedConv, input.text, JSON.stringify(picked), replyJson())
        editId = ""
        stashedText = ""
        replyInfo = null
        loadedKey = convId === "" ? "" : draftKey
        loadedAccount = accountId
        loadedConv = convId
        loadDraft()
    }
    // The draft of the loaded conversation from the core into the field.
    function loadDraft() {
        const d = loadedKey === "" ? null : Util.parseObject(Messaging.draftOf(loadedAccount, loadedConv))
        picked = d && d.picked ? d.picked : []
        // The quote comes back with its sender and preview (the core keeps them with the draft).
        const q = d && d.replyTo ? Util.parseObject(d.replyTo) : null
        replyInfo = q && q.id ? { id: String(q.id), sender: String(q.sender || ""), preview: String(q.preview || "") } : null
        setText(d ? d.text : "")
    }
    function saveDraftNow() {
        Messaging.saveDraft(loadedAccount, loadedConv, input.text, JSON.stringify(picked), replyJson())
    }
    // What was typed in the last moment before the program ends goes to the core before its last write.
    function flushPending() {
        if (draftTimer.running) {
            draftTimer.stop()
            saveDraftNow()
        }
    }
    // The panic lock: the field forgets the text, the quote and an edit under way, also in a chat
    // window, which is only hidden. Nothing is saved: the core deletes the drafts at the lock.
    function lockClear() {
        loading = true
        editId = ""
        stashedText = ""
        replyInfo = null
        picked = []
        input.text = ""
        loading = false
        draftTimer.stop()
    }
    // The quote as the core keeps it with the draft: `""` for none.
    function replyJson() {
        return replyInfo ? JSON.stringify({ id: replyInfo.id, sender: replyInfo.sender, preview: replyInfo.preview }) : ""
    }
    function saveSoon() {
        if (!loading && !editing && loadedKey !== "")
            draftTimer.restart()
    }
    // The snippet picker: "/" in an empty field, the button, or the command palette.
    function openSnippets() {
        if (usable && !editing)
            snippetPicker.show(accountId, convId)
    }
    function insertAt(text) {
        input.insert(input.cursorPosition, text)
        focusInput()
    }
    // The text as a quoted block: every line starts with "> " (an empty one with ">"), and the
    // block ends with a line break so that the answer starts on a line of its own. A very long text is cut.
    function quoted(text) {
        const chars = Array.from(String(text).replace(/\r\n?/g, "\n").replace(/\n+$/, ""))
        const body = chars.slice(0, maxQuote).join("") + (chars.length > maxQuote ? "\u2026" : "")
        return body.split("\n").map(l => l === "" ? ">" : "> " + l).join("\n") + "\n"
    }
    readonly property int maxQuote: 2000
    // Puts a quoted block at the cursor; the quote bar (the answer to a message) is not touched.
    function insertQuote(text) {
        if (!usable || editing || String(text).trim() === "")
            return
        const at = input.cursorPosition
        const lead = at > 0 && input.text.charAt(at - 1) !== "\n" ? "\n" : ""
        input.insert(at, lead + quoted(text))
        focusInput()
    }
    // Up in an empty field starts editing the last own message (only when the field holds nothing:
    // no text, no picked person, no quote, no edit under way).
    function emptyForEdit() {
        return usable && !editing && replyInfo === null && picked.length === 0 && input.length === 0
            && !input.inputMethodComposing && !mentionOpen
    }
    // Wraps the selection in a pair of marks, or inserts the pair and puts the cursor between.
    function wrapWith(open, close) {
        const a = input.selectionStart
        const b = input.selectionEnd
        if (a !== b) {
            input.insert(b, close)
            input.insert(a, open)
            input.select(a + open.length, b + open.length)
        } else {
            input.insert(input.cursorPosition, open + close)
            input.cursorPosition -= close.length
        }
    }
    function mark(m) { wrapWith(m, m) }
    // The lines the selection touches, as [start, end) in the text.
    function selectedLines() {
        const t = input.text
        const a = Math.min(input.selectionStart, input.selectionEnd)
        const b = Math.max(input.selectionStart, input.selectionEnd)
        const start = t.lastIndexOf("\n", a - 1) + 1
        const stop = t.indexOf("\n", b)
        return { start: start, stop: stop < 0 ? t.length : stop }
    }
    // Starts each selected line with a marker, or takes it off when all of them have it.
    function prefixLines(marker) {
        const r = selectedLines()
        const lines = input.text.slice(r.start, r.stop).split("\n")
        const has = l => (marker === "1. " ? /^\d+\. /.test(l) : l.indexOf(marker) === 0)
        const strip = l => (marker === "1. " ? l.replace(/^\d+\. /, "") : l.slice(marker.length))
        const off = lines.every(has)
        const out = lines.map((l, i) => off ? strip(l) : (marker === "1. " ? (i + 1) + ". " : marker) + l)
        input.remove(r.start, r.stop)
        input.insert(r.start, out.join("\n"))
        input.select(r.start, r.start + out.join("\n").length)
    }
    // # to ###: each press makes the heading of the lines one level deeper, the fourth takes it off.
    function cycleHeading() {
        const r = selectedLines()
        const first = input.text.slice(r.start, r.stop).split("\n")[0]
        const m = /^(#{1,3}) /.exec(first)
        const next = m ? (m[1].length < 3 ? "#".repeat(m[1].length + 1) + " " : "") : "# "
        const lines = input.text.slice(r.start, r.stop).split("\n").map(l => next + l.replace(/^#{1,3} /, ""))
        input.remove(r.start, r.stop)
        input.insert(r.start, lines.join("\n"))
    }
    function formatAction(kind) {
        switch (kind) {
        case "bold": mark("**"); break
        case "italic": mark("*"); break
        case "underline": wrapWith("<u>", "</u>"); break
        case "strike": mark("~~"); break
        case "code": mark("`"); break
        case "codeBlock": wrapWith("```\n", "\n```"); break
        case "quote": prefixLines("> "); break
        case "bullets": prefixLines("- "); break
        case "numbers": prefixLines("1. "); break
        case "heading": cycleHeading(); break
        case "link": linkMark(); break
        }
        focusInput()
    }
    // [text](address): the selection is the text, the cursor goes where the address is typed.
    function linkMark() {
        const a = input.selectionStart
        const b = input.selectionEnd
        if (a !== b) {
            input.insert(b, "]()")
            input.insert(a, "[")
            input.cursorPosition = b + 3
        } else {
            input.insert(input.cursorPosition, "[]()")
            input.cursorPosition -= 3
        }
    }
    function formatColor(name) {
        wrapWith("{color:" + name + "}", "{/color}")
        focusInput()
    }
    function updateFormat() {
        const t = input.text
        fmt = t.trim() === "" ? ({ html: "", plain: "", lost: [], formatted: false }) : (Util.parseObject(Messaging.formatPreview(accountId, t)) || ({ html: "", plain: "", lost: [], formatted: false }))
    }
    // Looks for an @word before the cursor and asks the backend for people with that name.
    function updateMention() {
        if (!canMention || !usable) {
            mentionStart = -1
            return
        }
        const before = input.text.slice(0, input.cursorPosition)
        const m = /(^|[\s(])@([^\s@]{0,40})$/.exec(before)
        if (!m) {
            mentionStart = -1
            mentionQuery = ""
            return
        }
        mentionStart = m.index + m[1].length
        if (mentionQuery !== m[2]) {
            mentionQuery = m[2]
            mentionIndex = 0
            mentionTimer.restart()
        }
    }
    function pickPerson(p) {
        const start = mentionStart
        const end = input.cursorPosition
        const label = "@" + p.name
        input.remove(start, end)
        input.insert(start, label + " ")
        picked = picked.filter(x => x.label !== label).concat([{ label: label, id: p.id }])
        mentionStart = -1
        mentionQuery = ""
        Messaging.clearPeople()
    }
    onReplyInfoChanged: saveSoon()
    onDraftKeyChanged: swapDraft()
    Component.onCompleted: swapDraft()
    // A chat window that closes takes its composer with it: a save still waiting goes out first.
    Component.onDestruction: flushPending()
    Connections {
        target: Privacy
        function onLockedChanged() {
            if (Privacy.locked)
                root.lockClear()
            else if (root.loadedKey !== "")
                root.loadDraft()
        }
    }
    Connections {
        target: Qt.application
        function onAboutToQuit() { root.flushPending() }
    }

    color: Theme.panel
    implicitHeight: row.implicitHeight + 2 * Theme.s3 + hint.height + bar.height + note.height + planned.height + recorder.height + formatArea.height

    Rectangle {
        width: parent.width
        height: 1
        color: Theme.line
    }
    Item {
        id: hint
        width: parent.width
        height: root.processOk ? 0 : hintText.implicitHeight + Theme.s2 * 2
        visible: !root.processOk
        Accessible.role: Accessible.AlertMessage
        Accessible.name: hintText.text
        Txt {
            id: hintText
            x: Theme.s3
            y: Theme.s2
            width: parent.width - 2 * Theme.s3
            text: App.tr("process-composer-hint", App.revision) + " " + root.processText
            color: Theme.warn
            font.pixelSize: Theme.fontSmall
        }
    }
    Timer {
        id: draftTimer
        interval: 600
        onTriggered: root.saveDraftNow()
    }
    Timer {
        id: mentionTimer
        interval: 180
        onTriggered: if (root.mentionStart >= 0)
            Messaging.searchPeople(root.accountId, root.mentionQuery)
    }
    // The reply or edit bar: names the message and has a way out.
    Rectangle {
        id: bar
        anchors.top: hint.bottom
        width: parent.width
        visible: root.replyInfo !== null || root.editing
        height: visible ? barRow.implicitHeight + Theme.s2 : 0
        color: Theme.panel
        Accessible.role: Accessible.StaticText
        Accessible.name: barTitle.text + ", " + barText.text
        RowLayout {
            id: barRow
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.leftMargin: Theme.s3
            anchors.rightMargin: Theme.s2
            anchors.verticalCenter: parent.verticalCenter
            spacing: Theme.s2
            Rectangle {
                Layout.preferredWidth: 3
                Layout.fillHeight: true
                radius: 1
                color: Theme.accent
            }
            Icon {
                name: root.editing ? "pencil-simple" : "arrow-bend-up-left"
                color: Theme.muted
                size: Theme.px(18)
            }
            ColumnLayout {
                spacing: 0
                Layout.fillWidth: true
                Txt {
                    id: barTitle
                    text: root.editing ? App.tr("composer-editing", App.revision)
                        : App.trArgs("composer-replying-to", JSON.stringify({ name: root.replyInfo ? root.replyInfo.sender : "" }), App.revision)
                    font.bold: true
                    font.pixelSize: Theme.fontSmall
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                Txt {
                    id: barText
                    text: root.editing ? Util.shortText(root.input.text, 120) : (root.replyInfo ? root.replyInfo.preview : "")
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
            }
            IconButton {
                glyph: "x"
                tip: App.tr(root.editing ? "composer-edit-cancel" : "composer-reply-cancel", App.revision)
                onClicked: root.cancelBar()
            }
        }
    }
    // Drafts that cannot be kept on disk: say so once something is typed.
    Item {
        id: note
        anchors.top: bar.bottom
        width: parent.width
        readonly property bool shown: Messaging.draftsStatus !== "stored" && Messaging.draftsStatus !== "" && input.text !== "" && !root.editing
        visible: shown
        height: shown ? noteText.implicitHeight + Theme.s1 : 0
        Accessible.role: Accessible.StaticText
        Accessible.name: noteText.text
        Txt {
            id: noteText
            x: Theme.s3
            width: parent.width - 2 * Theme.s3
            text: App.tr(Messaging.draftsStatus === "memory" ? "drafts-note-memory" : (Messaging.draftsStatus === "rolledback" ? "drafts-note-rolledback" : "drafts-note-unreadable"), App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
        }
    }
    // The marker: messages of this conversation wait for their time.
    Item {
        id: planned
        objectName: "planned"
        anchors.top: note.bottom
        width: parent.width
        visible: root.plannedHere !== null
        height: visible ? plannedRow.implicitHeight + Theme.s2 : 0
        Accessible.role: Accessible.StaticText
        Accessible.name: plannedText.text
        RowLayout {
            id: plannedRow
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.leftMargin: Theme.s3
            anchors.rightMargin: Theme.s2
            anchors.verticalCenter: parent.verticalCenter
            spacing: Theme.s2
            Icon {
                name: "clock"
                color: Theme.muted
                size: Theme.px(16)
            }
            Txt {
                id: plannedText
                text: root.plannedHere === null ? "" : App.trArgs("sched-marker", JSON.stringify({ n: root.plannedHere.count, when: Sched.whenText(root.plannedHere.nextMs, App.language) }), App.revision)
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
                elide: Text.ElideRight
                wrapMode: Text.NoWrap
                Layout.fillWidth: true
            }
            AppButton {
                objectName: "plannedShow"
                kind: "ghost"
                text: App.tr("sched-show-list", App.revision)
                onClicked: root.scheduledListRequested()
            }
        }
    }
    // A voice message is being recorded (VoiceRecorder.qml).
    VoiceRecorder {
        id: recorder
        anchors.top: planned.bottom
        width: parent.width
        accountId: root.accountId
        convId: root.convId
        usable: root.usable && !root.editing && !root.offline
    }
    Timer {
        id: formatTimer
        interval: 150
        onTriggered: root.updateFormat()
    }
    onAccountIdChanged: formatTimer.restart()
    onCapsChanged: formatTimer.restart()
    // The formatting bar, the preview of the message as the service gets it, and the note about
    // what it cannot show (the note never blocks sending).
    Column {
        id: formatArea
        objectName: "formatArea"
        anchors.top: recorder.bottom
        width: parent.width
        FormatBar {
            id: formatBar
            width: parent.width
            visible: root.barShown
            height: visible ? implicitHeight : 0
            richText: root.richText
            previewOn: root.previewOn
            usable: root.usable
            onAction: kind => root.formatAction(kind)
            onColorPicked: name => root.formatColor(name)
            onPreviewToggled: root.previewOn = !root.previewOn
        }
        Rectangle {
            id: previewBox
            objectName: "formatPreview"
            width: parent.width - 2 * Theme.s3
            x: Theme.s3
            readonly property bool shown: root.previewOn && root.barShown && input.text.trim() !== ""
            visible: shown
            height: shown ? previewText.implicitHeight + 2 * Theme.s2 : 0
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
            Accessible.role: Accessible.StaticText
            Accessible.name: App.tr("format-preview-title", App.revision) + ": " + root.fmt.plain
            Text {
                id: previewText
                x: Theme.s3
                y: Theme.s2
                width: parent.width - 2 * Theme.s3
                text: Util.paletteReadable(root.fmt.html, Theme.card)
                textFormat: Text.RichText
                wrapMode: Text.Wrap
                color: Theme.text
                font.family: Theme.fontFamily
                font.pixelSize: Theme.fontBody
                Accessible.ignored: true
            }
        }
        Item {
            id: formatNote
            objectName: "formatNote"
            width: parent.width
            readonly property bool shown: root.lostKinds.length > 0 && input.text.trim() !== ""
            visible: shown
            height: shown ? formatNoteText.implicitHeight + Theme.s1 : 0
            Accessible.role: Accessible.StaticText
            Accessible.name: formatNoteText.text
            Txt {
                id: formatNoteText
                x: Theme.s3
                width: parent.width - 2 * Theme.s3
                text: App.trArgs("format-notice", JSON.stringify({ kinds: root.lostText }), App.revision)
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
            }
        }
    }
    // The buttons, the input and the send button in one line; in a narrow window the input
    // and the send button get a line of their own and the buttons wrap below them.
    GridLayout {
        id: row
        readonly property bool narrow: width < Theme.px(600)
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.top: formatArea.bottom
        anchors.margins: Theme.s3
        columnSpacing: Theme.s2
        rowSpacing: Theme.s2

        Flow {
            id: tools
            // The width of the buttons in one line (a Flow given its own width would keep a wrap).
            readonly property real oneLine: {
                let w = 0, n = 0
                for (let i = 0; i < children.length; i++) {
                    if (children[i].visible) {
                        w += children[i].implicitWidth
                        n++
                    }
                }
                return w + Math.max(0, n - 1) * spacing
            }
            Layout.row: row.narrow ? 1 : 0
            Layout.column: 0
            Layout.columnSpan: row.narrow ? 3 : 1
            Layout.fillWidth: row.narrow
            Layout.preferredWidth: row.narrow ? -1 : oneLine
            Layout.alignment: Qt.AlignBottom
            spacing: Theme.s2

            IconButton {
                objectName: "attachButton"
                visible: root.canAttach && !root.editing
                enabled: root.usable
                glyph: "paperclip"
                tip: App.tr("composer-attach", App.revision)
                onClicked: root.attachRequested()
            }
            IconButton {
                objectName: "recordButton"
                // Only where the backend has voice messages; the microphone opens after the consent text.
                visible: root.caps.voiceMessages === true && root.canAttach && !root.editing
                enabled: root.usable && !recorder.busyElsewhere
                glyph: "microphone"
                tip: App.tr("composer-record", App.revision)
                onClicked: recorder.ask()
            }
            IconButton {
                objectName: "pollButton"
                visible: root.caps.polls === true && !root.editing
                enabled: root.usable
                glyph: "chart-bar-horizontal"
                tip: App.tr("poll-create", App.revision)
                onClicked: root.pollRequested()
            }
            PgpComposerButton {
                conversation: root.draftKey
                usable: root.usable && !root.editing
            }
            IconButton {
                id: snippetButton
                enabled: root.usable && !root.editing
                glyph: "file-text"
                tip: App.tr("composer-snippets", App.revision)
                onClicked: root.openSnippets()
            }
            IconButton {
                objectName: "sendLater"
                visible: !root.editing
                enabled: root.usable
                glyph: "clock"
                tip: App.tr("sched-send-later", App.revision)
                onClicked: root.sendLater()
            }
            FormatButton {
                id: formatToggle
                objectName: "formatToggle"
                visible: root.canFormat
                enabled: root.usable
                label: ("Aa")
                tip: App.tr(App.formatBar ? "format-hide" : "format-show", App.revision)
                checkable: true
                checked: App.formatBar
                onClicked: App.setUi("formatBar", App.formatBar ? "false" : "true")
            }
            IconButton {
                id: emojiButton
                enabled: root.usable
                glyph: "smiley"
                tip: App.tr("composer-emoji", App.revision)
                onClicked: emojiPicker.openFor(emojiButton, frame)
            }
        }

        Rectangle {
            id: frame
            objectName: "composerFrame"
            Layout.row: 0
            Layout.column: row.narrow ? 0 : 1
            Layout.columnSpan: row.narrow ? 2 : 1
            Layout.fillWidth: true
            Layout.alignment: Qt.AlignBottom
            implicitHeight: chip.implicitHeight + Math.min(input.implicitHeight, Theme.px(140)) + Theme.s2 + 2
            radius: Theme.radiusM
            color: Theme.card
            opacity: root.processOk ? 1 : 0.6
            border.width: input.activeFocus ? 2 : 1
            border.color: input.activeFocus ? Theme.focus : Theme.outline

            RowLayout {
                id: chip
                x: Theme.s3
                y: Theme.s2
                spacing: Theme.s2
                Accessible.role: Accessible.StaticText
                Accessible.name: writingAs.text
                AccountDot {
                    accountColor: root.accountColor
                    abbr: root.accountAbbr
                    label: root.accountName
                    size: Theme.px(14)
                    tip: false
                }
                Txt {
                    id: writingAs
                    text: App.trArgs("composer-writing-as", JSON.stringify({ account: root.accountName }), App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.NoWrap
                }
            }
            ScrollView {
                anchors.top: chip.bottom
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                TextArea {
                    id: input
                    enabled: root.usable
                    wrapMode: TextEdit.Wrap
                    selectByMouse: true
                    persistentSelection: true
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontBody
                    color: Theme.text
                    placeholderText: App.tr(root.offline ? "cache-composer-offline" : "composer-placeholder", App.revision)
                    placeholderTextColor: Theme.muted
                    selectionColor: Theme.accent
                    selectedTextColor: Theme.accentText
                    topPadding: Theme.s1
                    bottomPadding: Theme.s2
                    leftPadding: Theme.s3
                    rightPadding: Theme.s3
                    Accessible.name: App.tr("composer-placeholder", App.revision) + ", " + writingAs.text
                    Accessible.description: App.tr(root.ctrlToSend ? "shortcut-send-ctrl-hint" : "composer-send-hint", App.revision)
                    Accessible.role: Accessible.EditableText
                    background: null
                    onTextChanged: { root.saveSoon(); root.updateMention(); formatTimer.restart() }
                    onCursorPositionChanged: root.updateMention()
                    // Ctrl+Shift+C is code here, not the contacts of the window.
                    Keys.onShortcutOverride: event => {
                        if ((event.modifiers & Qt.ControlModifier) && (event.modifiers & Qt.ShiftModifier) && event.key === Qt.Key_C)
                            event.accepted = true
                    }
                    Keys.onPressed: event => {
                        const enter = event.key === Qt.Key_Return || event.key === Qt.Key_Enter
                        const ctrl = (event.modifiers & Qt.ControlModifier) !== 0
                        const shift = (event.modifiers & Qt.ShiftModifier) !== 0
                        if (root.mentionOpen) {
                            const n = root.people.length
                            if (event.key === Qt.Key_Down) { root.mentionIndex = (root.mentionIndex + 1) % n; event.accepted = true; return }
                            if (event.key === Qt.Key_Up) { root.mentionIndex = (root.mentionIndex + n - 1) % n; event.accepted = true; return }
                            if ((enter && !ctrl) || event.key === Qt.Key_Tab) { root.pickPerson(root.people[root.mentionIndex]); event.accepted = true; return }
                            if (event.key === Qt.Key_Escape) { root.mentionStart = -1; event.accepted = true; return }
                        }
                        if (event.key === Qt.Key_Up && event.modifiers === Qt.NoModifier && root.emptyForEdit()) {
                            root.editLastRequested()
                            event.accepted = root.editing
                            return
                        }
                        if (event.key === Qt.Key_Escape && (root.editing || root.replyInfo !== null)) {
                            root.cancelBar()
                            event.accepted = true
                            return
                        }
                        // "/" as the first character opens the snippet picker (the "/" is not typed).
                        if (event.text === "/" && !ctrl && input.text.trim() === "" && !root.editing && !input.inputMethodComposing) {
                            root.openSnippets()
                            event.accepted = true
                            return
                        }
                        if (ctrl && !shift && event.key === Qt.Key_B) { root.mark("**"); event.accepted = true; return }
                        if (ctrl && !shift && event.key === Qt.Key_I) { root.mark("*"); event.accepted = true; return }
                        if (ctrl && !shift && event.key === Qt.Key_U) { root.formatAction("underline"); event.accepted = true; return }
                        if (ctrl && !shift && event.key === Qt.Key_E) { root.mark("`"); event.accepted = true; return }
                        if (ctrl && shift && event.key === Qt.Key_X) { root.formatAction("strike"); event.accepted = true; return }
                        if (ctrl && shift && event.key === Qt.Key_C) { root.formatAction("code"); event.accepted = true; return }
                        // Ctrl+Enter sends in both modes; plain Enter only in the default one.
                        if (enter && !input.inputMethodComposing && (ctrl || (!root.ctrlToSend && !shift))) {
                            event.accepted = true
                            root.send()
                        }
                    }
                }
            }
        }
        IconButton {
            id: sendButton
            objectName: "sendButton"
            Layout.row: 0
            Layout.column: 2
            Layout.alignment: Qt.AlignBottom
            enabled: root.usable && input.text.trim() !== ""
            glyph: root.editing ? "check" : "paper-plane-right"
            tip: App.tr(root.editing ? "composer-edit-save" : root.ctrlToSend ? "shortcut-send-ctrl-hint" : "composer-send-hint", App.revision)
            Accessible.name: App.tr(root.editing ? "composer-edit-save" : "composer-send", App.revision)
            iconColor: Theme.accentText
            onClicked: {
                root.send()
                root.focusInput()
            }
            background: Rectangle {
                radius: Theme.radiusM
                opacity: sendButton.enabled ? 1 : 0.4
                color: sendButton.down ? Theme.accentPress : sendButton.hovered ? Theme.accentHover : Theme.accent
                border.width: sendButton.visualFocus ? 3 : 0
                border.color: Theme.focus
            }
        }
    }

    SnippetPicker {
        id: snippetPicker
        onChosen: text => root.insertAt(text)
        onClosed: root.focusInput()
    }
    EmojiPicker {
        id: emojiPicker
        onPicked: emoji => root.insertAt(emoji)
        onClosed: root.focusInput()
    }
    // The people whose name starts like the word after the @.
    Popup {
        id: mentions
        parent: frame
        visible: root.mentionOpen
        focus: false
        closePolicy: Popup.NoAutoClose
        y: -height - Theme.s1
        width: frame.width
        height: Math.min(list.contentHeight, Theme.px(220)) + 2 * padding
        padding: Theme.s1
        background: Rectangle {
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
        }
        contentItem: ListView {
            id: list
            model: root.people
            clip: true
            currentIndex: root.mentionIndex
            Accessible.role: Accessible.List
            Accessible.name: App.tr("composer-mention-list", App.revision)
            delegate: Rectangle {
                id: item
                required property var modelData
                required property int index
                width: ListView.view.width
                height: Math.max(Theme.touchMin, personCol.implicitHeight + Theme.s2)
                radius: Theme.radiusS
                color: index === root.mentionIndex ? Theme.hover : "transparent"
                Accessible.role: Accessible.ListItem
                Accessible.name: modelData.name + (modelData.detail ? ", " + modelData.detail : "")
                Accessible.selected: index === root.mentionIndex
                Column {
                    id: personCol
                    anchors.verticalCenter: parent.verticalCenter
                    x: Theme.s2
                    width: parent.width - 2 * Theme.s2
                    Txt {
                        width: parent.width
                        text: item.modelData.name
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                    }
                    Txt {
                        visible: !!item.modelData.detail
                        width: parent.width
                        text: item.modelData.detail || ""
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                    }
                }
                MouseArea {
                    anchors.fill: parent
                    onClicked: root.pickPerson(item.modelData)
                }
            }
        }
    }
}
