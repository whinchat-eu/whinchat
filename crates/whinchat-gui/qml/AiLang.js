.pragma library

// The name of a language code for the lists of the translation page; `tr` is `App.tr`, and a code
// without a text of its own is shown as the code (upper case).
function name(tr, rev, code) {
    const key = "ai-lang-" + code
    const t = tr(key, rev)
    return t === key ? String(code).toUpperCase() : t
}
