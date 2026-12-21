.pragma library

// Minimal Fluent reader for the GUI texts: `key = text`, indented continuation
// lines, `{ $var }` and one-level selectors with [one]/*[other]/[0] variants.
// shortcut: enough for locales/*/gui.ftl only; the real core uses fluent-rs.

function parse(source) {
    const messages = {}
    let key = null
    for (const raw of source.split("\n")) {
        if (raw.startsWith("#") || raw.trim() === "") {
            continue
        }
        const m = /^([a-z][a-z0-9-]*)\s*=\s*(.*)$/.exec(raw)
        if (m) {
            key = m[1]
            messages[key] = m[2]
        } else if (key !== null) {
            messages[key] += "\n" + raw.trim()
        }
    }
    return messages
}

function plural(n) {
    return n === 1 ? "one" : "other"
}

function format(messages, key, args) {
    let text = messages[key]
    if (text === undefined) {
        return key
    }
    args = args || {}
    const sel = /\{\s*\$(\w+)\s*->([\s\S]*)\}/.exec(text)
    if (sel) {
        const n = args[sel[1]]
        let fallback = ""
        let chosen = null
        for (const v of sel[2].split("\n")) {
            const vm = /^\s*(\*?)\[(\w+)\]\s*(.*)$/.exec(v)
            if (!vm) {
                continue
            }
            if (vm[1]) {
                fallback = vm[3]
            }
            if (vm[2] === String(n) || vm[2] === plural(n)) {
                chosen = vm[3]
            }
        }
        text = text.replace(sel[0], chosen !== null ? chosen : fallback)
    }
    return text.replace(/\{\s*\$(\w+)\s*\}/g, (_, name) => String(args[name])).trim()
}
