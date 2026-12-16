pragma Singleton
import QtQuick
import "IconData.js" as IconData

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
        return "data:image/svg+xml;utf8," + encodeURIComponent(svg.replace("currentColor", String(color)))
    }

    function parse(json) {
        try {
            const v = JSON.parse(json || "[]")
            return Array.isArray(v) ? v : []
        } catch (e) {
            return []
        }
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
    function shortTime(ms) {
        const loc = Qt.locale(language)
        const d = new Date(ms)
        const now = Date.now()
        if (sameDay(ms, now))
            return d.toLocaleTimeString(loc, Locale.ShortFormat)
        if (now - ms < 6 * 86400000)
            return d.toLocaleDateString(loc, "ddd")
        return d.toLocaleDateString(loc, Locale.ShortFormat)
    }

    function clockTime(ms) {
        return new Date(ms).toLocaleTimeString(Qt.locale(language), Locale.ShortFormat)
    }

    function longDate(ms) {
        return new Date(ms).toLocaleDateString(Qt.locale(language), Locale.LongFormat)
    }
}
