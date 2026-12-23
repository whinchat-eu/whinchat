pragma Singleton
import QtQuick
import "IconData.js" as IconData
import "Themes.js" as Themes

// Small helpers shared by several components.
QtObject {
    property string language: "en"   // bound to App.language by Main.qml
    // Phosphor icons use currentColor; Qt's SVG loader does not, so the colour is
    // written into the markup and handed over as a data URL (no shaders needed).
    function svgSource(name, color) {
        const svg = IconData.svg[name]
        if (svg === undefined) {
            console.warn("unknown icon", name)
            return ""
        }
        return "data:image/svg+xml;utf8," + encodeURIComponent(svg.split("currentColor").join(String(color)))
    }

    function parse(json) {
        try {
            const v = JSON.parse(json || "[]")
            return Array.isArray(v) ? v : []
        } catch (e) {
            return []
        }
    }

    // The policy's fixed value of a setting: {value, source}, or null when it is up to the person.
    function policyLock(json, key) {
        const v = parseObject(json)
        return v && v.locked && v.locked[key] ? v.locked[key] : null
    }

    // A JSON object, or null when the text is empty or not an object.
    function parseObject(json) {
        try {
            const v = JSON.parse(json || "null")
            return v !== null && typeof v === "object" && !Array.isArray(v) ? v : null
        } catch (e) {
            return null
        }
    }

    // "#rrggbb" (lower case) from "#abc", "abc", "#AABBCC" or "aabbcc"; "" when invalid.
    function normalizeHex(text) {
        let t = (text || "").trim().replace(/^#/, "")
        if (/^[0-9a-fA-F]{3}$/.test(t))
            t = t[0] + t[0] + t[1] + t[1] + t[2] + t[2]
        return /^[0-9a-fA-F]{6}$/.test(t) ? "#" + t.toLowerCase() : ""
    }

    // True when dark text reads better on this background (WCAG relative luminance).
    function isLight(hex) {
        const h = normalizeHex(hex)
        if (h === "")
            return false
        const lin = i => {
            const c = parseInt(h.substr(i, 2), 16) / 255
            return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4)
        }
        const l = 0.2126 * lin(1) + 0.7152 * lin(3) + 0.0722 * lin(5)
        // Dark text (#14283F, luminance about 0.02) wins once the contrast to it beats white's.
        return (l + 0.05) / 0.07 > 1.05 / (l + 0.05)
    }

    // Human readable size: "512 B", "1.5 kB", "2.0 MB".
    function bytesText(n) {
        const v = Number(n)
        if (!(v >= 0))
            return ""
        if (v < 1000)
            return Math.round(v) + " B"
        const units = ["kB", "MB", "GB"]
        let x = v / 1000
        let u = 0
        while (x >= 1000 && u < units.length - 1) {
            x /= 1000
            u++
        }
        return x.toLocaleString(Qt.locale(language), "f", x < 10 ? 1 : 0) + " " + units[u]
    }

    // Words of a comma separated list: "a, b" gives ["a", "b"]; empty text gives [].
    function splitList(text) {
        return (text || "").split(",").map(s => s.trim()).filter(s => s !== "")
    }

    // Host of an http(s) address, "" otherwise.
    function hostOf(url) {
        const m = /^https?:\/\/([^\/?#:]+)/i.exec(url || "")
        return m ? m[1].toLowerCase() : ""
    }

    // External addresses in a message text: [{url}].
    // shortcut: finds addresses in the text only; the contract has no attachment roles yet.
    function externalUrls(text) {
        const out = []
        const re = /https?:\/\/[^\s<>"]+/gi
        let m
        while ((m = re.exec(text || "")) !== null)
            out.push({ url: m[0].replace(/[.,;:!?)]+$/, "") })
        return out
    }

    // The addresses of the links in the rich text of a message (the core makes it, see
    // docs/gui-contract.md), `&amp;` undone. Only http and https addresses come out.
    function linksOf(html) {
        const out = []
        const re = /<a href="([^"<>]*)"/g
        let m
        while ((m = re.exec(html || "")) !== null) {
            const url = m[1].split("&amp;").join("&")
            if (/^https?:\/\//i.test(url) && out.indexOf(url) < 0)
                out.push(url)
        }
        return out
    }

    // The links of the rich text in `color`: Qt's text item has no property for it.
    function linkColored(html, color) {
        return (html || "").replace(/(<a href="[^"<>]*">)([\s\S]*?)<\/a>/g,
            (all, open, label) => open + "<font color=\"" + color + "\">" + label + "</font></a>")
    }

    // The text colours of the core's rich text (`color:#rrggbb`, the fixed palette) made
    // readable (4.5:1) on the background `bg`: the palette cannot suit every theme at once.
    function paletteReadable(html, bg) {
        return (html || "").replace(/color:(#[0-9a-f]{6})/g,
            (all, c) => "color:" + Themes.readableOn(c, String(bg), 4.5))
    }

    // The first `n` characters of a text on one line, with an ellipsis when cut.
    function shortText(text, n) {
        const t = (text || "").replace(/\s+/g, " ").trim()
        const chars = Array.from(t)
        return chars.length > n ? chars.slice(0, n - 1).join("") + "\u2026" : t
    }

    // Copies `items` into a ListModel row by row. Unlike a new array as model,
    // this keeps the delegates and the view's scroll position.
    function sync(model, items) {
        for (let i = 0; i < items.length; i++) {
            if (i < model.count)
                model.set(i, items[i])
            else
                model.append(items[i])
        }
        if (model.count > items.length)
            model.remove(items.length, model.count - items.length)
    }

    function initials(name) {
        const parts = (name || "").trim().split(/\s+/).filter(p => p.length > 0)
        if (parts.length === 0)
            return "?"
        const first = Array.from(parts[0])[0]
        const last = parts.length > 1 ? Array.from(parts[parts.length - 1])[0] : ""
        return (first + last).toUpperCase()
    }

    function hash(s) {
        let h = 0
        for (const c of (s || ""))
            h = (h * 31 + c.charCodeAt(0)) >>> 0
        return h
    }

    function sameDay(a, b) {
        return new Date(a).toDateString() === new Date(b).toDateString()
    }

    // Clock time today, weekday within the last week, else a short date.
    // 0 means "unknown" in the snapshot and gives "".
    function shortTime(ms) {
        if (!(ms > 0))
            return ""
        const loc = Qt.locale(language)
        const d = new Date(ms)
        const now = Date.now()
        if (sameDay(ms, now))
            return d.toLocaleTimeString(loc, Locale.ShortFormat)
        if (now - ms < 6 * 86400000)
            return d.toLocaleDateString(loc, "ddd")
        return d.toLocaleDateString(loc, Locale.ShortFormat)
    }

    // Clock time today, else weekday and clock time (for the last 24 hours).
    function dayTime(ms) {
        if (!(ms > 0))
            return ""
        if (sameDay(ms, Date.now()))
            return clockTime(ms)
        return new Date(ms).toLocaleDateString(Qt.locale(language), "ddd") + " " + clockTime(ms)
    }

    function clockTime(ms) {
        if (!(ms > 0))
            return ""
        return new Date(ms).toLocaleTimeString(Qt.locale(language), Locale.ShortFormat)
    }

    // Minutes and seconds of a duration, rounded to the second first (59.6 s is 1:00).
    function mmss(ms) {
        const s = Math.max(0, Math.round(ms / 1000))
        return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0")
    }

    // Date and time in the language of the app. Qt.formatDateTime(d, Locale.ShortFormat) would
    // read the enum as a Qt.DateFormat and give ISO text.
    function dateTime(ms) {
        if (!(ms > 0))
            return ""
        return new Date(ms).toLocaleString(Qt.locale(language), Locale.ShortFormat)
    }

    function longDate(ms) {
        return new Date(ms).toLocaleDateString(Qt.locale(language), Locale.LongFormat)
    }

    // How well `query` matches `text` when its characters have to appear in the text in order
    // (spaces in the query are ignored, case too): -1 for no match, else higher is better.
    // Whole substrings, the start of the text and the start of words score highest.
    // shortcut: takes the first place of each character (not the best alignment), good enough
    // for conversation titles.
    function fuzzy(query, text) {
        const q = (query || "").toLowerCase().replace(/\s+/g, "")
        const t = (text || "").toLowerCase()
        if (q === "")
            return 0
        let score = 0
        let from = 0
        let run = 0
        let prev = -2
        for (const c of q) {
            const at = t.indexOf(c, from)
            if (at < 0)
                return -1
            run = at === prev + 1 ? run + 1 : 0
            score += 1 + run * 2 + (at === 0 || " -_.:/(".indexOf(t[at - 1]) >= 0 ? 4 : 0)
            prev = at
            from = at + 1
        }
        const whole = t.indexOf(q)
        if (whole >= 0)
            score += 10 + (whole === 0 ? 10 : 0)
        return score - Math.min(t.length, 60) * 0.05
    }
}
