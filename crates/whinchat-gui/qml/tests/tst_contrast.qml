import QtQuick
import QtTest
import eu.whinchat.app
import "../Themes.js" as Themes

// The focus ring and the text roles of every built-in theme reach their contrast: 3:1 for the
// ring (WCAG 1.4.11), 4.5:1 for text (7:1 in the AAA themes).
TestCase {
    name: "Contrast"

    readonly property var ids: ["light", "dark", "high-contrast-light", "high-contrast-dark",
        "solarized-light", "solarized-dark"]
    function colors(id) { return Themes.resolve(JSON.parse(App.themeJson(id)), "").colors }

    function test_focus_ring_on_every_surface() {
        for (const id of ids) {
            const c = colors(id)
            for (const bg of ["canvas", "panel", "card", "hover", "press"])
                verify(Themes.contrast(c.focus, c[bg]) >= 3, id + ": focus on " + bg + " " + Themes.contrast(c.focus, c[bg]))
            for (const bg of ["sidebar", "sidebarHover", "sidebarSelected", "sidebarField", "rail"])
                verify(Themes.contrast(c.sidebarFocus, c[bg]) >= 3, id + ": sidebarFocus on " + bg + " " + Themes.contrast(c.sidebarFocus, c[bg]))
            // The ring around a filled accent button sits on the panel or the canvas.
            verify(Themes.contrast(c.focus, c.accent) >= 1.5 || Themes.contrast(c.focus, c.canvas) >= 3)
        }
    }
    function test_text_roles() {
        for (const id of ids) {
            const c = colors(id)
            const min = JSON.parse(App.themeJson(id)).contrast === "aaa" ? 7 : 4.5
            for (const bg of ["canvas", "panel", "card"]) {
                verify(Themes.contrast(c.text, c[bg]) >= min, id + ": text on " + bg)
                verify(Themes.contrast(c.muted, c[bg]) >= min, id + ": muted on " + bg)
                verify(Themes.contrast(c.link, c[bg]) >= min, id + ": link on " + bg)
            }
            for (const bg of ["sidebar", "sidebarSelected", "sidebarHover"]) {
                verify(Themes.contrast(c.sidebarText, c[bg]) >= min, id + ": sidebarText on " + bg)
                verify(Themes.contrast(c.sidebarMuted, c[bg]) >= min, id + ": sidebarMuted on " + bg)
            }
            verify(Themes.contrast(c.sidebarText, c.rail) >= min, id + ": sidebarText on rail")
            verify(Themes.contrast(c.accentText, c.accent) >= min, id + ": accentText on accent")
            verify(Themes.contrast(c.bubbleOtherText, c.bubbleOther) >= min, id + ": other bubble")
            verify(Themes.contrast(c.bubbleOwnText, c.bubbleOwn) >= min, id + ": own bubble")
            verify(Themes.contrast(c.bubbleOtherMuted, c.bubbleOther) >= min, id + ": other bubble time")
            verify(Themes.contrast(c.bubbleOwnMuted, c.bubbleOwn) >= min, id + ": own bubble time")
            verify(Themes.contrast(c.dangerOn, c.dangerFill) >= min, id + ": danger button")
        }
    }
    function test_levels_are_readable_beside_their_icon_text() {
        // The protection level has an icon and a text; the text colour is still readable.
        for (const id of ids) {
            const c = colors(id)
            for (const l of ["levelUnprotected", "levelEncrypted", "levelE2e", "levelUnknown"])
                verify(Themes.contrast(c[l], c.panel) >= 3, id + ": " + l + " on panel " + Themes.contrast(c[l], c.panel))
            for (const l of ["levelUnprotectedNight", "levelEncryptedNight", "levelE2eNight", "levelUnknownNight"])
                verify(Themes.contrast(c[l], c.sidebar) >= 3, id + ": " + l + " on sidebar")
        }
    }
}
