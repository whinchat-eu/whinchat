import QtQuick
import QtTest
import eu.whinchat.app

// Renders the real UI in several states and saves PNGs (run by shots.sh with qml6,
// which fills in @OUT@ and @MAIN@).
TestCase {
    id: root
    name: "Shots"
    when: win !== null

    property var win: null
    readonly property string outDir: "@OUT@"
    readonly property string only: "@ONLY@"   // regular expression for scene names (env ONLY), empty = all

    // First object below `obj` (items and popups) for which `pred` holds; each object once.
    function find(obj, pred, seen) {
        seen = seen || []
        if (obj === null || obj === undefined || seen.indexOf(obj) >= 0)
            return null
        seen.push(obj)
        if (pred(obj))
            return obj
        const kids = Array.from(obj.data || [])
        if (obj.contentItem)
            kids.push(obj.contentItem)
        for (let i = 0; i < kids.length; i++) {
            const r = find(kids[i], pred, seen)
            if (r)
                return r
        }
        return null
    }
    function findIn(pred) {
        return find(win.contentItem, pred) || find(win.overlay, pred)
    }

    function setup(size, theme, lang) {
        win.width = size.w
        win.height = size.h
        App.theme = theme
        if (App.language !== lang)
            App.setLanguage(lang)
    }
    function reset() {
        win.closePopups()
        App.init()
        App.signInState = "idle"
        App.errorText = ""
        App.connection = "connected"
        App.selectConversation("", "")
        win.chatOpen = false
        win.addingAccount = false
    }
    function open(account, conv) {
        App.selectConversation(account, conv)
    }
    // Scrolls the settings page with this heading down (the dialog is shorter than the page).
    function scrollPage(title, y) {
        const page = findIn(o => o.title === title && o.contentItem && o.contentItem.contentY !== undefined)
        if (page)
            page.contentItem.contentY = y
    }
    // A voice message of the demo conversation (the mock Media makes the clip).
    function addVoice() {
        if (App.history["corp:alpha|c2"].some(m => m.id === "voice1"))
            return
        App.mutateMessages("corp:alpha", "c2", list => {
            list.push({ id: "voice1", sender: "Demo Delta", text: "", sentAtMs: Date.now(), fromMe: false, pending: false, failed: false, externalUnlocked: false,
                        attachmentsJson: JSON.stringify([{ id: "vm1", name: "voice-message.ogg", size: 4000, mime: "audio/ogg", kind: "audio", thumb: false }]) })
            return list
        })
    }
    function wipeAccounts() {
        for (const id of ["corp:alpha", "corp:beta", "talk:gamma", "talk:delta"])
            App.signOut(id)
    }

    readonly property var wide: ({ w: 1100, h: 700 })
    readonly property var tall: ({ w: 1100, h: 1000 })
    readonly property var narrow: ({ w: 420, h: 760 })
    readonly property var scenes: [
        { name: "01-wide-light-en", size: wide, theme: "light", lang: "en", run: () => open("corp:alpha", "c1") },
        { name: "02-wide-dark-en", size: wide, theme: "dark", lang: "en", run: () => open("corp:alpha", "c1") },
        { name: "03-wide-light-de-empty", size: wide, theme: "light", lang: "de", run: () => {} },
        { name: "04-narrow-list-light", size: narrow, theme: "light", lang: "en", run: () => {} },
        { name: "05-narrow-chat-dark", size: narrow, theme: "dark", lang: "en", run: () => { open("corp:alpha", "c1"); win.chatOpen = true } },
        { name: "06-area-private-dark-gamma", size: wide, theme: "dark", lang: "en", run: () => { App.selectArea("p"); open("talk:gamma", "c7") } },
        { name: "07-area-work-light-de", size: wide, theme: "light", lang: "de", run: () => { App.selectArea("w"); open("corp:alpha", "c2") } },
        { name: "08-signin-backends-light", size: wide, theme: "light", lang: "en", run: () => wipeAccounts() },
        { name: "09-signin-kind-light", size: wide, theme: "light", lang: "en", run: () => { wipeAccounts(); findIn(o => typeof o.choose === "function").choose("corp") } },
        { name: "10-signin-server-dark-de", size: wide, theme: "dark", lang: "de", run: () => { wipeAccounts(); findIn(o => typeof o.choose === "function").choose("talk") } },
        { name: "11-signin-code-dark", size: wide, theme: "dark", lang: "en", run: () => { wipeAccounts(); App.beginSignIn("corp", "work", false, "") } },
        { name: "12-signin-loginflow-light", size: wide, theme: "light", lang: "en", run: () => { wipeAccounts(); App.beginSignIn("talk", "", true, "cloud.example.invalid"); findIn(o => o.manualAddress !== undefined).manualAddress = true } },
        { name: "13-signin-browser-light-de", size: wide, theme: "light", lang: "de", run: () => { wipeAccounts(); App.beginSignIn("corp", "personal", true, ""); findIn(o => o.manualAddress !== undefined).manualAddress = true } },
        { name: "14-signin-failed-narrow", size: narrow, theme: "light", lang: "en", run: () => { App.beginSignIn("corp", "work", false, ""); App.errorText = "Demo error: the sign-in was refused."; App.signInState = "failed" } },
        { name: "15-error-reconnecting", size: wide, theme: "light", lang: "en", run: () => { open("corp:alpha", "c2"); App.connection = "reconnecting"; App.errorText = "Demo error: the message could not be sent." } },
        { name: "16-offline-empty-chat", size: wide, theme: "dark", lang: "en", run: () => { open("corp:alpha", "c3"); App.connection = "offline" } },
        { name: "20-settings-general-light", size: wide, theme: "light", lang: "en", run: () => { open("corp:alpha", "c1"); win.openSettings("general") } },
        { name: "21-settings-accounts-light-de", size: wide, theme: "light", lang: "de", run: () => win.openSettings("accounts") },
        { name: "22-settings-account-dark", size: wide, theme: "dark", lang: "en", run: () => win.openSettings("accounts", "corp:beta") },
        { name: "23-settings-account-blocked-light", size: wide, theme: "light", lang: "en", run: () => win.openSettings("accounts", "talk:delta") },
        { name: "24-settings-areas-light", size: wide, theme: "light", lang: "en", run: () => win.openSettings("areas") },
        { name: "25-settings-security-dark", size: wide, theme: "dark", lang: "en", run: () => win.openSettings("security") },
        { name: "26-settings-privacy-light-de", size: wide, theme: "light", lang: "de", run: () => win.openSettings("privacy") },
        { name: "27-datasheet-light", size: wide, theme: "light", lang: "en", run: () => win.openSettings("privacy", "talk:gamma") },
        { name: "28-datasheet-dark-de", size: wide, theme: "dark", lang: "de", run: () => win.openSettings("privacy", "corp:alpha") },
        { name: "29-connections-dark", size: wide, theme: "dark", lang: "en", run: () => win.openSettings("connections") },
        { name: "30-settings-narrow-pages", size: narrow, theme: "light", lang: "en", run: () => win.openSettings("general") },
        { name: "31-settings-narrow-account-dark", size: narrow, theme: "dark", lang: "de", run: () => win.openSettings("accounts", "corp:alpha") },
        { name: "60-settings-backup-light", size: wide, theme: "light", lang: "en", run: () => win.openSettings("backup") },
        { name: "61-settings-backup-preview-dark-de", size: wide, theme: "dark", lang: "de", run: () => { win.openSettings("backup"); App.previewImport("/home/demo/whinchat-settings.json") } },
        { name: "62-settings-backup-applied-light", size: wide, theme: "light", lang: "en", run: () => { win.openSettings("backup"); App.previewImport("/home/demo/whinchat-settings.json"); App.applyImport(); } },
        { name: "63-settings-privacy-updates-light", size: wide, theme: "light", lang: "en", run: () => win.openSettings("privacy") },
        { name: "64-update-notice-light", size: wide, theme: "light", lang: "en", run: () => { open("corp:alpha", "c1"); App.setCheckUpdates(true) } },
        { name: "65-settings-notifications-light", size: wide, theme: "light", lang: "en", run: () => win.openSettings("notifications") },
        { name: "66-settings-notifications-areas-dark-de", size: wide, theme: "dark", lang: "de", run: () => { Notifications.pause("1h"); Notifications.setEnabled("w", false); win.openSettings("notifications") },
          after: () => { scrollPage("Benachrichtigungen", 560); wait(200) } },
        { name: "67-settings-notifications-tray-light-fr", size: wide, theme: "light", lang: "fr", run: () => { Notifications.recordedJson = JSON.stringify([{ title: "Demo Charlie", body: "Nouveau message" }]); win.openSettings("notifications") },
          after: () => { scrollPage("Notifications", 1400); wait(200) } },
        { name: "32-security-quantum-light", size: wide, theme: "light", lang: "en", run: () => { open("corp:alpha", "c1"); win.openSecurity("corp:alpha", "c1", "Demo Zeta") } },
        { name: "33-security-e2e-dark-de", size: wide, theme: "dark", lang: "de", run: () => { open("corp:alpha", "c2"); win.openSecurity("corp:alpha", "c2", "Team Delta") } },
        { name: "34-security-unprotected-light", size: wide, theme: "light", lang: "en", run: () => win.openSecurity("talk:gamma", "", "Demo Gamma") },
        { name: "35-security-unknown-dark", size: wide, theme: "dark", lang: "en", run: () => win.openSecurity("talk:delta", "", "Demo Delta") },
        { name: "36-allow-unprotected-light", size: wide, theme: "light", lang: "en", run: () => findIn(o => typeof o.ask === "function" && o.accountId !== undefined).ask("talk:delta", "Demo Delta") },
        { name: "37-allow-unprotected-dark-de", size: wide, theme: "dark", lang: "de", run: () => findIn(o => typeof o.ask === "function" && o.accountId !== undefined).ask("talk:delta", "Demo Delta") },
        { name: "38-delete-all-light-de", size: wide, theme: "light", lang: "de", run: () => { win.openSettings("privacy"); findIn(o => o.requireWord !== undefined && o.requireWord !== "").open() } },
        { name: "39-area-prompt-light", size: wide, theme: "light", lang: "en", run: () => findIn(o => typeof o.add === "function" && typeof o.rename === "function").add() },
        { name: "40-presence-menu-light", size: wide, theme: "light", lang: "en", run: () => { open("corp:beta", "c4"); win.openPresence() } },
        { name: "41-external-unlocked-light", size: wide, theme: "light", lang: "en", run: () => { open("corp:alpha", "c1"); App.unlockExternal("corp:alpha", "c1", App.history["corp:alpha|c1"][5].id) } },
        { name: "70-messages-rich-light", size: tall, theme: "light", lang: "en", run: () => open("corp:alpha", "c2") },
        { name: "71-messages-rich-dark-de", size: tall, theme: "dark", lang: "de", run: () => open("corp:alpha", "c2") },
        { name: "72-message-menu-light", size: wide, theme: "light", lang: "en", run: () => { open("corp:alpha", "c2"); wait(300); const v = findIn(o => typeof o.askReaction === "function"); v.openMenu(v.messageList.itemAtIndex(2), 40, 20) } },
        { name: "73-emoji-picker-dark", size: wide, theme: "dark", lang: "en", run: () => { open("corp:alpha", "c2"); wait(300); const v = findIn(o => typeof o.askReaction === "function"); v.askReaction(v.messageList.itemAtIndex(2), v.messageList.itemAtIndex(2)) } },
        { name: "74-reply-bar-light-de", size: wide, theme: "light", lang: "de", run: () => { open("corp:alpha", "c2"); wait(300); const v = findIn(o => typeof o.replyTo === "function"); v.replyTo(v.messageList.itemAtIndex(2)) } },
        { name: "75-mention-list-light", size: wide, theme: "light", lang: "en", run: () => { open("corp:alpha", "c2"); wait(300); const v = findIn(o => typeof o.replyTo === "function"); v.composerItem.input.text = "Hello @Br"; v.composerItem.input.cursorPosition = 9; wait(400) } },
        { name: "76-transfers-narrow-dark", size: narrow, theme: "dark", lang: "en", run: () => { open("corp:alpha", "c2"); win.chatOpen = true; Messaging.begin(false, "corp:alpha", "c2", "files1", "a2", "build-logs.zip", 3145728); Messaging.update(1, { done: 1200000 }); Messaging.begin(true, "corp:alpha", "c2", "", "", "report.pdf", 5000); Messaging.finish(2, "failed", "The service refused this file.") } },
        { name: "77-media-gallery-light", size: wide, theme: "light", lang: "en", run: () => { open("corp:alpha", "c2"); wait(300); addVoice(); const v = findIn(o => typeof o.openGallery === "function"); v.openGallery(); wait(300) } },
        { name: "78-media-viewer-dark-de", size: wide, theme: "dark", lang: "de", run: () => { open("corp:alpha", "c2"); wait(300); const v = findIn(o => typeof o.openGallery === "function"); v.viewPicture("", ""); wait(300) } },
        { name: "79-voice-card-light", size: wide, theme: "light", lang: "en", run: () => { open("corp:alpha", "c2"); wait(300); addVoice(); Media.loadVoice("corp:alpha", "c2", "voice1", "vm1"); Media.play(Media.fileKey("corp:alpha", "c2", "voice1", "vm1"), 0); Media.advance(1200); wait(300) } },
        { name: "7a-recording-dark-fr", size: wide, theme: "dark", lang: "fr", run: () => { Messaging.capsOverride = ({ "corp:alpha": { voiceMessages: true } }); open("corp:alpha", "c2"); wait(300); const v = findIn(o => typeof o.openGallery === "function"); v.composerItem.recorderItem.consented = true; v.composerItem.recorderItem.start(); Media.advance(7400); wait(300) } },
        { name: "7b-recording-consent-light", size: wide, theme: "light", lang: "en", run: () => { Messaging.capsOverride = ({ "corp:alpha": { voiceMessages: true } }); open("corp:alpha", "c2"); wait(300); const v = findIn(o => typeof o.openGallery === "function"); v.composerItem.recorderItem.ask(); wait(300) } },
        { name: "80-calendar-week-light", size: wide, theme: "light", lang: "en", run: () => { open("corp:alpha", "c1"); win.openCalendar(); wait(300); const d = findIn(o => typeof o.setMode === "function" && o.spanDays !== undefined); d.anchor = d.startOfDay(Date.now()); wait(300); d.grid.select(1); wait(100) } },
        { name: "86-calendar-confirm-light", size: wide, theme: "light", lang: "en", run: () => { Calendar.setEditAllowed("corp:alpha", true); win.openCalendar(); wait(300); const d = findIn(o => typeof o.setMode === "function" && o.spanDays !== undefined); d.anchor = d.startOfDay(Date.now()); wait(300); Calendar.proposeEdit("create", "corp:alpha", "", JSON.stringify({ title: "Design workshop", location: "Room Lighthouse", startMs: d.anchor + 15 * 3600000, endMs: d.anchor + 16.5 * 3600000, allDay: false })); wait(400) } },
        { name: "85-calendar-week-dark-de", size: wide, theme: "dark", lang: "de", run: () => { win.openCalendar(); wait(300); const d = findIn(o => typeof o.setMode === "function" && o.spanDays !== undefined); d.anchor = d.startOfDay(Date.now()); wait(300) } },
        { name: "81-calendar-agenda-dark-de", size: wide, theme: "dark", lang: "de", run: () => { win.openCalendar(); wait(300); findIn(o => typeof o.setMode === "function" && o.spanDays !== undefined).setMode("agenda"); wait(300) } },
        { name: "82-calendar-permission-light", size: wide, theme: "light", lang: "en", run: () => { Calendar.accountOverride = ({ "corp:beta": { status: "denied", scope: "Calendars.Read" } }); Calendar.touch(); win.openCalendar(); wait(300) } },
        { name: "83-calendar-settings-light", size: tall, theme: "light", lang: "en", run: () => { Calendar.setBusyBlock("corp:alpha", "corp:beta", true); win.openSettings("accounts", "corp:alpha"); wait(300); const f = findIn(o => typeof o.contentY === "number" && o.contentHeight > 1200 && o.visible); if (f) { f.contentY = f.contentHeight - f.height; wait(200) } } },
        { name: "84-calendar-settings-dark-fr", size: tall, theme: "dark", lang: "fr", run: () => { Calendar.setBusyBlock("corp:alpha", "corp:beta", true); Calendar.setRealtime("corp:alpha", "corp:beta", true, true); Calendar.dryRun("corp:alpha", "corp:beta"); win.openSettings("accounts", "corp:alpha"); wait(300); const f = findIn(o => typeof o.contentY === "number" && o.contentHeight > 1200 && o.visible); if (f) { f.contentY = f.contentHeight - f.height; wait(200) } } },
        { name: "42-empty-lists", size: wide, theme: "light", lang: "en", run: () => { wipeAccounts(); App.convs = []; App.refresh() } }
    ]

    function test_shots() {
        for (const s of scenes) {
            if (only !== "" && !new RegExp(only).test(s.name))
                continue
            setup(s.size, s.theme, s.lang)
            reset()
            try { s.run() } catch (e) { console.log("scene failed:", s.name, e) }
            wait(700)
            if (s.after)
                s.after()
            const img = grabImage(win.contentItem)
            img.save(outDir + "/" + s.name + ".png")
            wait(100)
        }
        Qt.quit()
    }

    Component.onCompleted: {
        const c = Qt.createComponent("@MAIN@")
        const w = c.createObject(null)
        if (!w)
            console.warn(c.errorString())
        App.init()
        win = w
    }
}
