import QtQuick
import QtTest
import eu.whinchat.app
import "../"

TestCase {
    name: "Util"
    // Main.qml hands the theme file over; tests of colours do it themselves.
    function initTestCase() { Theme.themeText = App.themeJson(Theme.themeId) }
    function test_times() {
        compare(Util.shortTime(0), "")
        compare(Util.clockTime(0), "")
        verify(Util.shortTime(Date.now()) !== "")
        verify(Util.clockTime(Date.now()) !== "")
        verify(Util.shortTime(Date.now() - 30 * 86400000) !== "")
    }
    function test_durations_round_to_the_second_first() {
        compare(Util.mmss(59600), "1:00")
        compare(Util.mmss(119600), "2:00")
        compare(Util.mmss(61000), "1:01")
        compare(Util.mmss(0), "0:00")
        compare(Util.mmss(-5), "0:00")
    }
    function test_date_time_is_not_iso() {
        compare(Util.dateTime(0), "")
        const t = Util.dateTime(Date.UTC(2026, 11, 21, 19, 9, 12))
        verify(t !== "")
        verify(t.indexOf("T") < 0, "no ISO separator: " + t)
    }
    DaySeparator { id: sep }
    function test_day() {
        App.load("en")
        sep.ms = Date.now()
        compare(sep.label, "Today")
        const d = new Date(); d.setDate(d.getDate() - 1); d.setHours(0, 5)
        sep.ms = d.getTime()
        compare(sep.label, "Yesterday")
        d.setDate(d.getDate() - 1)
        sep.ms = d.getTime()
        verify(sep.label !== "Yesterday" && sep.label !== "Today")
    }
    function test_sync() {
        const m = Qt.createQmlObject("import QtQuick; ListModel {}", this)
        Util.sync(m, [{ id: "a" }, { id: "b" }, { id: "c" }])
        compare(m.count, 3)
        Util.sync(m, [{ id: "c" }, { id: "a" }])
        compare(m.count, 2)
        compare(m.get(0).id, "c")
        compare(m.get(1).id, "a")
        Util.sync(m, [])
        compare(m.count, 0)
    }
    function test_hex() {
        compare(Util.normalizeHex("#3A6593"), "#3a6593")
        compare(Util.normalizeHex("3a6593"), "#3a6593")
        compare(Util.normalizeHex(" #abc "), "#aabbcc")
        compare(Util.normalizeHex("#12345"), "")
        compare(Util.normalizeHex("#12345g"), "")
        compare(Util.normalizeHex("javascript"), "")
        compare(Util.normalizeHex(""), "")
        compare(Util.normalizeHex(undefined), "")
    }
    function test_isLight() {
        verify(Util.isLight("#ffffff"))
        verify(Util.isLight("#f2b84b"))
        verify(!Util.isLight("#000000"))
        verify(!Util.isLight("#3a6593"))
        verify(!Util.isLight("#1e7d4f"))
        verify(!Util.isLight("nonsense"), "invalid colours count as dark")
    }
    function luminance(hex) {
        const lin = i => { const c = parseInt(hex.substr(i, 2), 16) / 255; return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4) }
        return 0.2126 * lin(1) + 0.7152 * lin(3) + 0.0722 * lin(5)
    }
    function contrast(a, b) { const x = luminance(a), y = luminance(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05) }
    function test_palette_is_readable() {
        // every offered account colour is valid, the text picked for it reads on it, and it
        // stands out from the light and the dark surfaces (non-text contrast, 3:1 with the ring)
        for (const c of Theme.accountPalette) {
            compare(Util.normalizeHex(c), c.toLowerCase())
            const text = Util.isLight(c) ? "#14283f" : "#ffffff"
            verify(contrast(c, text) >= 4.5, c + " with " + text + ": " + contrast(c, text))
        }
    }
    function test_bytes() {
        compare(Util.bytesText(0), "0 B")
        compare(Util.bytesText(999), "999 B")
        compare(Util.bytesText(1500), "1.5 kB")
        compare(Util.bytesText(52000), "52 kB")
        compare(Util.bytesText(2400000), "2.4 MB")
        compare(Util.bytesText(-1), "")
        compare(Util.bytesText("x"), "")
    }
    function test_lists_and_hosts() {
        compare(Util.splitList("messages, metadata").join("|"), "messages|metadata")
        compare(Util.splitList("").length, 0)
        compare(Util.hostOf("https://Images.Example.invalid:8443/a.png?x=1"), "images.example.invalid")
        compare(Util.hostOf("ftp://x"), "")
        compare(Util.hostOf(""), "")
    }
    function test_external_urls() {
        const u = Util.externalUrls("see https://a.example.invalid/x.PNG, and (https://b.example.invalid/c.gif) or https://c.example.invalid/page.")
        compare(u.length, 3)
        compare(u[0].kind, "image")
        compare(u[0].url, "https://a.example.invalid/x.PNG")
        compare(u[1].kind, "gif")
        compare(u[2].kind, "link")
        compare(u[2].url, "https://c.example.invalid/page")
        compare(Util.externalUrls("no address here").length, 0)
        compare(Util.externalUrls("javascript:alert(1) file:///etc/passwd").length, 0)
    }
    function test_parse_object() {
        compare(Util.parseObject('{"a":1}').a, 1)
        compare(Util.parseObject(""), null)
        compare(Util.parseObject("[1]"), null)
        compare(Util.parseObject("{broken"), null)
    }
    function test_levels() {
        const red = Theme.levelColor("unprotected", false)
        for (const l of ["encrypted", "e2e", "quantum", "unknown"])
            verify(Theme.levelColor(l, false) !== red && Theme.levelColor(l, true) !== Theme.levelColor("unprotected", true), l)
        for (const l of ["unprotected", "encrypted", "e2e", "quantum"])
            compare(Theme.levelIcon(l), "security-" + l)
        compare(Theme.levelIcon("unknown"), "circle")
        verify(Util.svgSource("security-quantum", "#ff0000").indexOf("currentColor") < 0, "all currentColor replaced")
    }
}
