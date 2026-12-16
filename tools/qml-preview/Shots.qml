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

    function setup(size, theme, lang) {
        win.width = size.w
        win.height = size.h
        App.theme = theme
        if (App.language !== lang)
            App.setLanguage(lang)
    }
    function reset() {
        App.seed()
        App.signInState = "idle"
        App.errorText = ""
        App.connection = "connected"
        App.presence = "available"
        App.selectConversation("")
        win.chatOpen = false
        win.addingAccount = false
    }

    readonly property var wide: ({ w: 1100, h: 700 })
    readonly property var narrow: ({ w: 420, h: 760 })
    readonly property var scenes: [
        { name: "01-wide-light-en", size: wide, theme: "light", lang: "en", run: () => App.selectConversation("c1") },
        { name: "02-wide-dark-en", size: wide, theme: "dark", lang: "en", run: () => App.selectConversation("c1") },
        { name: "03-wide-light-de-empty", size: wide, theme: "light", lang: "de", run: () => {} },
        { name: "04-narrow-list-light", size: narrow, theme: "light", lang: "en", run: () => {} },
        { name: "05-narrow-chat-dark", size: narrow, theme: "dark", lang: "en", run: () => { App.selectConversation("c1"); win.chatOpen = true } },
        { name: "06-signin-choose-light", size: wide, theme: "light", lang: "en", run: () => { App.signOut("a1"); App.signOut("a2") } },
        { name: "07-signin-code-dark", size: wide, theme: "dark", lang: "en", run: () => { App.signOut("a1"); App.signOut("a2"); App.beginSignIn("work", false) } },
        { name: "08-signin-browser-light-de", size: wide, theme: "light", lang: "de", run: () => { App.signOut("a1"); App.signOut("a2"); App.beginSignIn("personal", true) } },
        { name: "09-signin-failed-narrow", size: narrow, theme: "light", lang: "en", run: () => { App.beginSignIn("work", false); App.errorText = "Demo error: the sign-in was refused."; App.signInState = "failed" } },
        { name: "10-error-reconnecting", size: wide, theme: "light", lang: "en", run: () => { App.selectConversation("c2"); App.connection = "reconnecting"; App.errorText = "Demo error: the message could not be sent." } },
        { name: "11-offline-empty-chat", size: wide, theme: "dark", lang: "en", run: () => { App.selectConversation("c3"); App.connection = "offline" } },
        { name: "12-settings-light", size: wide, theme: "light", lang: "en", run: () => { App.selectConversation("c1"); win.openSettings() } },
        { name: "13-accounts-popup-dark", size: wide, theme: "dark", lang: "en", run: () => { App.selectConversation("c1"); win.openAccounts() } },
        { name: "14-presence-menu-light", size: wide, theme: "light", lang: "en", run: () => { App.selectConversation("c2"); win.openPresence() } },
        { name: "15-empty-lists", size: wide, theme: "light", lang: "en", run: () => { App.conversationsJson = "[]" } }
    ]

    function test_shots() {
        for (const s of scenes) {
            reset()
            setup(s.size, s.theme, s.lang)
            s.run()
            wait(700)
            const img = grabImage(win.contentItem)
            img.save(outDir + "/" + s.name + ".png")
            win.closePopups()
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
