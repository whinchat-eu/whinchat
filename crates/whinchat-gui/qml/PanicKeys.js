.pragma library

// The key text of the panic lock shortcut ("Ctrl+Alt+L") from a key press. Pure functions, tested in
// tst_privlock.qml. The core checks the text again (privprefs::valid_shortcut).

const KEY_0 = 0x30, KEY_9 = 0x39, KEY_A = 0x41, KEY_Z = 0x5a
const KEY_F1 = 0x01000030, KEY_F12 = 0x0100003b

// `key` is the Qt key code; the others tell which modifiers are held. Empty for a key that is
// not allowed (a lone modifier, punctuation, arrows ...) or a combination that would lock while
// typing (a letter or digit without Ctrl, Alt or Meta).
function sequenceOf(key, ctrl, alt, shift, meta) {
    let name = ""
    if (key >= KEY_A && key <= KEY_Z)
        name = String.fromCharCode(key)
    else if (key >= KEY_0 && key <= KEY_9)
        name = String.fromCharCode(key)
    else if (key >= KEY_F1 && key <= KEY_F12)
        name = "F" + (key - KEY_F1 + 1)
    if (name === "")
        return ""
    const strong = ctrl || alt || meta
    if (!strong && name[0] !== "F")
        return ""
    const parts = []
    if (ctrl) parts.push("Ctrl")
    if (alt) parts.push("Alt")
    if (shift) parts.push("Shift")
    if (meta) parts.push("Meta")
    parts.push(name)
    return parts.join("+")
}

// Combinations the app and the text field use while the person works. The panic shortcut is an
// application shortcut and would win over them, so it is never one of these (docs/shortcuts.md).
const RESERVED = ["Ctrl+K", "Ctrl+F", "Ctrl+B", "Ctrl+I", "Ctrl+U", "Ctrl+E", "Ctrl+W",
    "Ctrl+A", "Ctrl+C", "Ctrl+V", "Ctrl+X", "Ctrl+Z", "Ctrl+Y",
    "Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5", "Ctrl+6", "Ctrl+7", "Ctrl+8", "Ctrl+9",
    "Ctrl+Shift+C", "Ctrl+Shift+F", "Ctrl+Shift+L", "Ctrl+Shift+B", "Ctrl+Shift+M", "Ctrl+Shift+U",
    "Ctrl+Shift+N", "Ctrl+Shift+K", "Ctrl+Shift+X", "Ctrl+Shift+Z", "F1", "F5", "F6", "Shift+F6",
    // Calls: accept, decline, hang up, mute, camera.
    "Ctrl+Alt+A", "Ctrl+Alt+D", "Ctrl+Alt+H", "Ctrl+Alt+M", "Ctrl+Alt+V"]

function isReserved(seq) {
    return RESERVED.indexOf(seq) >= 0
}

// Whether `text` is a plain tracker parameter name or a prefix with a trailing star, as the core
// accepts them (tracker::normalize_pattern); lower case is applied.
function patternOf(text) {
    const t = String(text || "").trim().toLowerCase()
    if (t === "" || t.length > 64)
        return ""
    const star = t.endsWith("*")
    const stem = star ? t.slice(0, -1) : t
    if (!/^[a-z0-9_.-]+$/.test(stem) || (star && stem.length < 3))
        return ""
    return t
}
