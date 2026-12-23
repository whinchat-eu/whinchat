.pragma library

// Theme data: the colour maths (WCAG 2.x contrast), the validator for theme
// files and the custom accent colour. Pure functions, no QML types; the schema
// is documented in docs/themes.md and tested in qml/tests/tst_themes.qml.

const VERSION = 1

// Every colour a theme file must define, in `colors`. Values are "#rrggbb"; `scrim`
// may also be "#aarrggbb" (Qt order); a value "@accent", "@accentText", "@accentHover",
// "@accentPress" or "@link" refers to that role after the custom accent is applied.
const ROLES = [
    "canvas", "panel", "card", "line", "outline", "hover", "press", "scrim",
    "text", "muted", "link", "focus",
    "accent", "accentHover", "accentPress", "accentText",
    "bubbleOther", "bubbleOtherText", "bubbleOtherMuted", "bubbleOwn", "bubbleOwnText", "bubbleOwnMuted",
    "sidebar", "sidebarHover", "sidebarSelected", "sidebarField", "sidebarOutline", "sidebarLine",
    "sidebarText", "sidebarMuted", "sidebarFocus", "rail",
    "dangerFill", "dangerOn", "success", "danger", "dangerBg", "warn", "warnBg",
    "presenceAvailable", "presenceBusy", "presenceAway", "presenceOther",
    "presenceAvailableNight", "presenceBusyNight", "presenceAwayNight", "presenceOtherNight",
    "levelUnprotected", "levelEncrypted", "levelE2e", "levelUnknown",
    "levelUnprotectedNight", "levelEncryptedNight", "levelE2eNight", "levelUnknownNight",
    "avatarText"
]
const TOKENS = ["accent", "accentText", "accentHover", "accentPress", "link"]
const KEYS = ["version", "id", "name", "dark", "contrast", "colors", "avatarColors"]

// Colour pairs that must be readable: [foreground, background, "t" (text) or "n" (graphic)].
// Text needs 4.5:1 (7:1 at contrast level "aaa"), graphics and borders 3:1 (4.5:1).
const PAIRS = (function () {
    const p = []
    for (const b of ["canvas", "panel", "card", "hover", "press"])
        p.push(["text", b, "t"])
    for (const b of ["canvas", "panel", "card"]) {
        for (const f of ["muted", "link", "success", "danger", "warn"])
            p.push([f, b, "t"])
        p.push(["outline", b, "n"], ["focus", b, "n"])
    }
    for (const b of ["accent", "accentHover", "accentPress"])
        p.push(["accentText", b, "t"])
    p.push(["bubbleOtherText", "bubbleOther", "t"], ["bubbleOtherMuted", "bubbleOther", "t"],
           ["bubbleOwnText", "bubbleOwn", "t"], ["bubbleOwnMuted", "bubbleOwn", "t"],
           ["outline", "bubbleOther", "n"])
    for (const b of ["sidebar", "sidebarHover", "sidebarSelected", "sidebarField", "rail"])
        p.push(["sidebarText", b, "t"])
    for (const b of ["sidebar", "sidebarSelected"])
        p.push(["sidebarMuted", b, "t"])
    p.push(["sidebarOutline", "sidebar", "n"], ["sidebarFocus", "sidebar", "n"],
           ["dangerOn", "dangerFill", "t"], ["danger", "dangerBg", "t"], ["warn", "warnBg", "t"])
    for (const n of ["presenceAvailable", "presenceBusy", "presenceAway", "presenceOther",
                     "levelUnprotected", "levelEncrypted", "levelE2e", "levelUnknown"])
        p.push([n, "card", "n"], [n + "Night", "sidebar", "n"])
    return p
})()

// "#rrggbb" (lower case) from "#abc", "abc", "#AABBCC" or "aabbcc"; "" when invalid.
function normalizeHex(text) {
    let t = String(text === undefined || text === null ? "" : text).trim().replace(/^#/, "")
    if (/^[0-9a-fA-F]{3}$/.test(t))
        t = t[0] + t[0] + t[1] + t[1] + t[2] + t[2]
    return /^[0-9a-fA-F]{6}$/.test(t) ? "#" + t.toLowerCase() : ""
}

// Red, green, blue (0 to 255) of "#rrggbb" or "#aarrggbb"; the alpha is dropped.
function rgb(hex) {
    const h = String(hex).replace(/^#/, "").slice(-6)
    return [0, 2, 4].map(i => parseInt(h.substr(i, 2), 16))
}

function luminance(hex) {
    const lin = v => {
        const c = v / 255
        return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4)
    }
    const [r, g, b] = rgb(hex)
    return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

// WCAG contrast ratio, 1 to 21.
function contrast(a, b) {
    const la = luminance(a)
    const lb = luminance(b)
    return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05)
}

// [hue 0..360, saturation 0..1, lightness 0..1]
function toHsl(hex) {
    const [r, g, b] = rgb(hex).map(v => v / 255)
    const mx = Math.max(r, g, b)
    const mn = Math.min(r, g, b)
    const l = (mx + mn) / 2
    const d = mx - mn
    if (d === 0)
        return [0, 0, l]
    const s = d / (1 - Math.abs(2 * l - 1))
    let h = mx === r ? ((g - b) / d) % 6 : mx === g ? (b - r) / d + 2 : (r - g) / d + 4
    h = (h * 60 + 360) % 360
    return [h, s, l]
}

function fromHsl(h, s, l) {
    const c = (1 - Math.abs(2 * l - 1)) * s
    const x = c * (1 - Math.abs((h / 60) % 2 - 1))
    const m = l - c / 2
    const [r, g, b] = h < 60 ? [c, x, 0] : h < 120 ? [x, c, 0] : h < 180 ? [0, c, x]
        : h < 240 ? [0, x, c] : h < 300 ? [x, 0, c] : [c, 0, x]
    return "#" + [r, g, b].map(v => {
        const n = Math.max(0, Math.min(255, Math.round((v + m) * 255)))
        return (n < 16 ? "0" : "") + n.toString(16)
    }).join("")
}

function withLightness(hex, l) {
    const [h, s] = toHsl(hex)
    return fromHsl(h, s, Math.max(0, Math.min(1, l)))
}

// Resolves "@accent" style references; returns {colors, error}.
function resolveTokens(colors) {
    const out = {}
    for (const k of Object.keys(colors)) {
        const v = colors[k]
        if (typeof v === "string" && v[0] === "@") {
            const ref = colors[v.slice(1)]
            if (TOKENS.indexOf(v.slice(1)) < 0 || typeof ref !== "string" || ref[0] === "@")
                return { colors: null, error: k + ": cannot resolve " + v }
            out[k] = ref
        } else {
            out[k] = v
        }
    }
    return { colors: out, error: "" }
}

// The theme in a JSON text; a grey placeholder (never shown) while the text is missing or
// broken, so bindings do not run into undefined colours at start-up.
function parse(text) {
    try {
        const t = JSON.parse(text)
        if (validate(t).ok)
            return t
    } catch (e) {
        // fall through
    }
    const colors = {}
    for (const r of ROLES)
        colors[r] = "#808080"
    return { version: VERSION, id: "placeholder", name: "", dark: false, colors: colors, avatarColors: ["#808080"] }
}

function isColor(v, allowAlpha) {
    return typeof v === "string" && (/^#[0-9a-fA-F]{6}$/.test(v) || (allowAlpha && /^#[0-9a-fA-F]{8}$/.test(v)))
}

// Checks a parsed theme object. Returns {ok, errors}: an incomplete theme (a role,
// field or the version is missing or wrong), a malformed colour or a pair of colours
// below the contrast of its level (see PAIRS) is rejected, every problem is listed.
function validate(theme) {
    const errors = []
    if (theme === null || typeof theme !== "object" || Array.isArray(theme))
        return { ok: false, errors: ["theme is not an object"] }
    if (theme.version !== VERSION)
        errors.push("version must be " + VERSION)
    if (typeof theme.id !== "string" || !/^[a-z][a-z0-9-]{0,39}$/.test(theme.id))
        errors.push("id must be 1 to 40 characters of a-z, 0-9 and -, starting with a letter")
    if (typeof theme.name !== "string" || theme.name.trim() === "" || theme.name.length > 60)
        errors.push("name must be 1 to 60 characters")
    if (typeof theme.dark !== "boolean")
        errors.push("dark must be true or false")
    if (theme.contrast !== undefined && theme.contrast !== "aa" && theme.contrast !== "aaa")
        errors.push("contrast must be \"aa\" or \"aaa\"")
    for (const k of Object.keys(theme)) {
        if (KEYS.indexOf(k) < 0)
            errors.push("unknown field " + k)
    }
    const colors = theme.colors
    if (colors === null || typeof colors !== "object" || Array.isArray(colors)) {
        errors.push("colors must be an object")
        return { ok: false, errors: errors }
    }
    for (const r of ROLES) {
        const v = colors[r]
        if (v === undefined)
            errors.push("missing colour " + r)
        else if (typeof v === "string" && v[0] === "@" && TOKENS.indexOf(v.slice(1)) >= 0 && v.slice(1) !== r)
            continue
        else if (!isColor(v, r === "scrim"))
            errors.push("colour " + r + " is not #rrggbb")
    }
    for (const k of Object.keys(colors)) {
        if (ROLES.indexOf(k) < 0)
            errors.push("unknown colour " + k)
    }
    const av = theme.avatarColors
    if (!Array.isArray(av) || av.length < 1 || av.length > 16 || !av.every(v => isColor(v, false)))
        errors.push("avatarColors must list 1 to 16 colours as #rrggbb")
    if (errors.length > 0)
        return { ok: false, errors: errors }
    const res = resolveTokens(colors)
    if (res.colors === null)
        return { ok: false, errors: [res.error] }
    const aaa = theme.contrast === "aaa"
    const need = { t: aaa ? 7 : 4.5, n: aaa ? 4.5 : 3 }
    for (const [f, b, kind] of PAIRS) {
        const r = contrast(res.colors[f], res.colors[b])
        if (r < need[kind])
            errors.push("contrast " + f + " on " + b + " is " + r.toFixed(2) + ", needs " + need[kind])
    }
    for (const a of av) {
        const r = contrast(res.colors.avatarText, a)
        if (r < need.t)
            errors.push("contrast avatarText on " + a + " is " + r.toFixed(2) + ", needs " + need.t)
    }
    return { ok: errors.length === 0, errors: errors }
}

// Candidates for a lightness near `l`, nearest first: l, l+d, l-d, l+2d, ...
function lightnessSteps(l) {
    const out = [l]
    for (let i = 1; i <= 100; i++) {
        if (l + i / 100 <= 1)
            out.push(l + i / 100)
        if (l - i / 100 >= 0)
            out.push(l - i / 100)
    }
    return out
}

// `hex` with its lightness moved as little as needed to reach `min` against `bg`.
function readableOn(hex, bg, min) {
    for (const l of lightnessSteps(toHsl(hex)[2])) {
        const cand = withLightness(hex, l)
        if (contrast(cand, bg) >= min)
            return cand
    }
    return contrast("#ffffff", bg) > contrast("#000000", bg) ? "#ffffff" : "#000000"
}

// The text colour for a button fill: the theme's own, white or black, whichever first
// reaches `min` on all three fill states; null when none does.
function textOn(fills, preferred, min) {
    let best = null
    let bestRatio = 0
    for (const fg of [preferred, "#ffffff", "#000000"]) {
        const r = Math.min(...fills.map(f => contrast(fg, f)))
        if (r >= min)
            return { color: fg, ratio: r }
        if (r > bestRatio) {
            best = fg
            bestRatio = r
        }
    }
    return { color: null, ratio: bestRatio, best: best }
}

function states(accent) {
    const l = toHsl(accent)[2]
    return [accent, withLightness(accent, l + 0.07), withLightness(accent, l - 0.06)]
}

// The accent colour a person chose, made readable on this theme's surfaces. Returns
//   accent, accentHover, accentPress, accentText  the button fill, its states and its text
//   link                                          the accent as text or line on the surfaces
//   fillAdjusted, linkAdjusted                    true when the colour had to change
//   fillRatio, linkRatio                          contrast achieved (text on fill; link on the worst surface)
// The nearest lightness that passes wins; hue and saturation stay. `colors` are the
// theme's colours with tokens resolved, `aaa` selects the 7:1 level.
function deriveAccent(hex, colors, aaa) {
    const min = aaa ? 7 : 4.5
    const want = normalizeHex(hex)
    const l0 = toHsl(want)[2]
    let fill = want
    let txt = null
    for (const l of lightnessSteps(l0)) {
        const cand = withLightness(want, l)
        txt = textOn(states(cand), colors.accentText, min)
        if (txt.color !== null) {
            fill = cand
            break
        }
    }
    if (txt.color === null) {
        // Cannot happen with black and white at 0 and 1; keep the theme's own colours.
        return null
    }
    const surfaces = [colors.canvas, colors.panel, colors.card]
    const onSurfaces = c => Math.min(...surfaces.map(s => contrast(c, s)))
    let link = fill
    for (const l of lightnessSteps(toHsl(fill)[2])) {
        const cand = withLightness(fill, l)
        if (onSurfaces(cand) >= min) {
            link = cand
            break
        }
    }
    const [accent, hover, press] = states(fill)
    return {
        accent: accent, accentHover: hover, accentPress: press, accentText: txt.color, link: link,
        fillAdjusted: fill !== want, linkAdjusted: link !== want,
        fillRatio: txt.ratio, linkRatio: onSurfaces(link)
    }
}

// A theme with the person's accent applied: {colors, info}. `info` is the result of
// deriveAccent, or null when no (valid) accent was chosen. Tokens are resolved.
// An invalid theme (a role missing) gives empty colours; check with validate() first.
function resolve(theme, accentHex) {
    const base = resolveTokens(theme.colors).colors || {}
    const want = normalizeHex(accentHex)
    if (want === "")
        return { colors: base, info: null }
    const info = deriveAccent(want, base, theme.contrast === "aaa")
    if (info === null)
        return { colors: base, info: null }
    const colors = Object.assign({}, theme.colors, {
        accent: info.accent, accentHover: info.accentHover, accentPress: info.accentPress,
        accentText: info.accentText, link: info.link
    })
    return { colors: resolveTokens(colors).colors, info: info }
}
