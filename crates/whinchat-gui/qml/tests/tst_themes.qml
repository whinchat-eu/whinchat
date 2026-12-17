import QtQuick
import QtTest
import eu.whinchat.app
import "../Themes.js" as Themes

TestCase {
    name: "Themes"

    readonly property var ids: ["light", "dark", "high-contrast-light", "high-contrast-dark",
        "solarized-light", "solarized-dark"]
    readonly property var accents: ["#ef7a2e", "#ffff00", "#808080", "#000000", "#ffffff", "#ff0000",
        "#00ff00", "#0000ff", "#3a6593", "#c2570c", "#b8860b", "#5e6b7d", "#00ffff", "#7f7f7f"]

    function cleanup() {
        use("system")
        Theme.accentChoice = ""
    }
    // What Main.qml does: the mode, and the JSON text of that theme.
    function use(mode) {
        Theme.mode = mode
        Theme.themeText = App.themeJson(Theme.themeId)
    }
    function file(id) { return JSON.parse(App.themeJson(id)) }
    function copy(o) { return JSON.parse(JSON.stringify(o)) }
    function fails(theme, part) {
        const r = Themes.validate(theme)
        verify(!r.ok, "should be rejected: " + part)
        verify(r.errors.some(e => e.indexOf(part) >= 0), part + " in " + JSON.stringify(r.errors))
    }

    // --- contrast maths
    function test_contrast_values() {
        fuzzyCompare(Themes.contrast("#000000", "#ffffff"), 21, 0.001)
        fuzzyCompare(Themes.contrast("#ffffff", "#000000"), 21, 0.001)
        fuzzyCompare(Themes.contrast("#123456", "#123456"), 1, 0.0001)
        // Reference values of the WCAG definition.
        fuzzyCompare(Themes.contrast("#777777", "#ffffff"), 4.48, 0.01)
        fuzzyCompare(Themes.contrast("#767676", "#ffffff"), 4.54, 0.01)
        fuzzyCompare(Themes.contrast("#ff0000", "#ffffff"), 3.998, 0.01)
        fuzzyCompare(Themes.contrast("#0000ff", "#ffffff"), 8.59, 0.01)
        fuzzyCompare(Themes.luminance("#808080"), 0.2159, 0.001)
    }
    function test_alpha_is_ignored() {
        compare(Themes.luminance("#80ffffff"), Themes.luminance("#ffffff"))
    }
    function test_hex_and_hsl() {
        compare(Themes.normalizeHex("ABC"), "#aabbcc")
        compare(Themes.normalizeHex(" #A8430A "), "#a8430a")
        compare(Themes.normalizeHex("#12"), "")
        compare(Themes.normalizeHex(null), "")
        for (const h of ["#ef7a2e", "#000000", "#ffffff", "#3a6593", "#00ff00"]) {
            const [hue, s, l] = Themes.toHsl(h)
            compare(Themes.fromHsl(hue, s, l), h)
        }
        verify(Themes.toHsl(Themes.withLightness("#3a6593", 0.9))[2] > 0.88)
    }

    // --- the files
    function test_builtin_themes_are_valid() {
        for (const id of ids) {
            const t = file(id)
            compare(t.id, id)
            const r = Themes.validate(t)
            verify(r.ok, id + ": " + r.errors.join("; "))
        }
        verify(file("high-contrast-dark").contrast === "aaa")
        verify(file("solarized-light").dark === false && file("solarized-dark").dark === true)
    }
    function test_high_contrast_reaches_aaa() {
        for (const id of ["high-contrast-light", "high-contrast-dark"]) {
            const c = Themes.resolve(file(id), "").colors
            for (const b of ["canvas", "panel", "card"]) {
                verify(Themes.contrast(c.text, c[b]) >= 7, id + " text on " + b)
                verify(Themes.contrast(c.muted, c[b]) >= 7, id + " muted on " + b)
                verify(Themes.contrast(c.link, c[b]) >= 7, id + " link on " + b)
            }
            verify(Themes.contrast(c.accentText, c.accent) >= 7)
        }
    }

    function test_parse_gives_a_placeholder_for_broken_text() {
        compare(Themes.parse("").id, "placeholder")
        compare(Themes.parse("{").id, "placeholder")
        compare(Themes.parse("[]").id, "placeholder")
        const t = file("dark")
        delete t.colors.card
        compare(Themes.parse(JSON.stringify(t)).id, "placeholder")
        compare(Themes.parse(App.themeJson("dark")).id, "dark")
        compare(Themes.parse("").colors.text, "#808080")
    }

    // --- the validator
    function test_validator_rejects_incomplete_themes() {
        const base = copy(file("light"))
        let t = copy(base); delete t.colors.card
        fails(t, "missing colour card")
        t = copy(base); delete t.colors
        fails(t, "colors must be an object")
        t = copy(base); delete t.version
        fails(t, "version")
        t = copy(base); t.version = 2
        fails(t, "version")
        t = copy(base); delete t.avatarColors
        fails(t, "avatarColors")
        t = copy(base); delete t.dark
        fails(t, "dark")
        t = copy(base); t.id = "Bad Id"
        fails(t, "id")
        t = copy(base); t.name = ""
        fails(t, "name")
        t = copy(base); t.extra = 1
        fails(t, "unknown field extra")
        t = copy(base); t.colors.bogus = "#000000"
        fails(t, "unknown colour bogus")
        t = copy(base); t.contrast = "ultra"
        fails(t, "contrast must be")
        verify(!Themes.validate(null).ok && !Themes.validate([]).ok && !Themes.validate("x").ok)
    }
    function test_validator_rejects_bad_colours() {
        const base = copy(file("dark"))
        for (const bad of ["red", "#12345", "#gggggg", 5, null, "#12345678"]) {
            const t = copy(base)
            t.colors.canvas = bad
            fails(t, "colour canvas is not #rrggbb")
        }
        const t = copy(base)
        t.colors.scrim = "#12345678"       // alpha is only allowed for the scrim
        verify(Themes.validate(t).ok)
        t.colors.accent = "@accent"
        fails(t, "colour accent")
        const u = copy(base)
        u.colors.bubbleOwn = "@canvas"
        fails(u, "colour bubbleOwn")
        const v = copy(base)
        v.avatarColors = ["#3a6593", "nope"]
        fails(v, "avatarColors")
    }
    function test_validator_rejects_low_contrast() {
        const t = copy(file("light"))
        t.colors.text = "#f0e8d8"
        fails(t, "contrast text on canvas")
        const u = copy(file("dark"))
        u.colors.muted = "#2a4a6a"
        fails(u, "contrast muted on")
        const w = copy(file("light"))
        w.colors.outline = w.colors.card
        fails(w, "contrast outline on card")
        const x = copy(file("light"))
        x.avatarColors = ["#ffff00"]
        fails(x, "avatarText")
        // AA colours do not pass at the AAA level.
        const y = copy(file("light"))
        y.contrast = "aaa"
        fails(y, "needs 7")
        // Every problem is listed, not just the first.
        const z = copy(file("light"))
        delete z.colors.card; delete z.colors.rail; z.version = 0
        compare(Themes.validate(z).errors.length, 3)
    }

    // --- the custom accent
    function test_accent_keeps_a_readable_colour() {
        const c = Themes.resolve(file("light"), "").colors
        const info = Themes.deriveAccent("#3a6593", c, false)
        compare(info.accent, "#3a6593")
        verify(!info.fillAdjusted && !info.linkAdjusted)
        compare(info.accentText, "#ffffff")
        verify(info.fillRatio >= 4.5 && info.linkRatio >= 4.5)
    }
    function test_accent_is_adjusted_when_unreadable() {
        // Yellow as a link on a light surface: the fill may stay, the link goes darker.
        const light = Themes.resolve(file("light"), "").colors
        const y = Themes.deriveAccent("#ffff00", light, false)
        verify(y.linkAdjusted)
        verify(y.linkRatio >= 4.5)
        verify(Themes.toHsl(y.link)[2] < Themes.toHsl("#ffff00")[2])
        compare(Themes.toHsl(y.link)[0], Themes.toHsl("#ffff00")[0])
        // The same colour on a dark surface is already readable as a link.
        const dark = Themes.resolve(file("dark"), "").colors
        verify(!Themes.deriveAccent("#ffff00", dark, false).linkAdjusted)
        // A dark blue on a dark surface: the link goes lighter.
        const b = Themes.deriveAccent("#000080", dark, false)
        verify(b.linkAdjusted && b.linkRatio >= 4.5)
        verify(Themes.toHsl(b.link)[2] > Themes.toHsl("#000080")[2])
        // The nearest passing lightness: one step less would not pass.
        const w = Themes.withLightness(b.link, Themes.toHsl(b.link)[2] - 0.01)
        verify(Math.min(...[dark.canvas, dark.panel, dark.card].map(s => Themes.contrast(w, s))) < 4.5)
    }
    function test_accent_text_colour_switches() {
        const light = Themes.resolve(file("light"), "").colors
        const dark = Themes.deriveAccent("#f5d000", light, false)
        compare(dark.accentText === "#ffffff", false)   // dark text on yellow
        verify(dark.fillRatio >= 4.5)
        const navy = Themes.deriveAccent("#10203a", light, false)
        compare(navy.accentText, "#ffffff")
    }
    function test_accent_at_the_extremes() {
        for (const id of ids) {
            const base = file(id)
            const aaa = base.contrast === "aaa"
            for (const hex of accents) {
                const r = Themes.resolve(base, hex)
                verify(r.info !== null, id + " " + hex)
                verify(r.info.fillRatio >= (aaa ? 7 : 4.5), id + " " + hex + " fill " + r.info.fillRatio)
                verify(r.info.linkRatio >= (aaa ? 7 : 4.5), id + " " + hex + " link " + r.info.linkRatio)
                // The themed result still passes the validator.
                const t = copy(base)
                t.colors = r.colors
                const v = Themes.validate(t)
                verify(v.ok, id + " " + hex + ": " + v.errors.join("; "))
            }
        }
    }
    function test_accent_changes_the_roles_and_references() {
        const r = Themes.resolve(file("dark"), "#3a6593")
        verify(r.colors.accent !== "#ef7a2e")
        compare(r.colors.bubbleOwn, r.colors.accent)       // "@accent" follows the choice
        compare(r.colors.bubbleOwnText, r.colors.accentText)
        verify(r.colors.canvas === file("dark").colors.canvas)
        // No or a broken choice leaves the theme's own colours.
        compare(Themes.resolve(file("dark"), "").info, null)
        compare(Themes.resolve(file("dark"), "blue").colors.accent, "#ef7a2e")
    }

    // --- the Theme singleton
    function test_theme_follows_the_mode() {
        use("solarized-dark")
        compare(Theme.themeId, "solarized-dark")
        verify(Theme.dark)
        compare(String(Theme.canvas), "#002b36")
        use("high-contrast-light")
        verify(!Theme.dark && Theme.highContrast)
        compare(String(Theme.text), "#000000")
        use("light")
        verify(!Theme.highContrast)
        compare(String(Theme.canvas), "#f7eee1")
        use("no-such-theme")
        compare(Theme.themeId, "light")
        use("system")
        verify(["light", "dark"].indexOf(Theme.themeId) >= 0)
    }
    function test_theme_applies_the_accent() {
        use("light")
        compare(String(Theme.accent), "#ef7a2e")
        Theme.accentChoice = "#3a6593"
        compare(String(Theme.accent), "#3a6593")
        compare(String(Theme.accentText), "#ffffff")
        verify(Theme.accentInfo !== null)
        Theme.accentChoice = ""
        compare(String(Theme.accent), "#ef7a2e")
        compare(Theme.accentInfo, null)
    }
    function test_presence_and_level_colours_come_from_the_theme() {
        use("light")
        compare(String(Theme.presenceColor("available", false)), "#1e8a4c")
        compare(String(Theme.presenceColor("available", true)), "#4cc38a")
        compare(String(Theme.levelColor("unprotected", false)), "#c62828")
        compare(String(Theme.levelColor("quantum", true)), "#4cd08f")
        use("dark")
        compare(String(Theme.presenceColor("dnd", false)), "#ff6b63")
    }
}
