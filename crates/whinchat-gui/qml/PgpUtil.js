.pragma library

// Helpers of the OpenPGP pages.

// A fingerprint in groups of four.
function spaced(fp) {
    return String(fp || "").replace(/(.{4})/g, "$1 ").trim()
}

// The text after `file://`.
function localPath(url) {
    return decodeURIComponent(url.toString().replace(/^file:\/\//, ""))
}

function parse(json) {
    try {
        const v = JSON.parse(json || "{}")
        return v && typeof v === "object" ? v : {}
    } catch (e) {
        return {}
    }
}
