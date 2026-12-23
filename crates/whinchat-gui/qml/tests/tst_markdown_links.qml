import QtQuick
import QtTest
import eu.whinchat.app
import "../"
import "../Themes.js" as Themes

// The helpers for the rich text of a message: finding its links and colouring them.
TestCase {
    name: "MarkdownLinks"

    function test_links_are_found_and_unescaped() {
        const html = '<b>x</b> <a href="https://example.invalid/a?b=1&amp;c=2">the page</a> and <a href="http://b.invalid/">b</a>'
        compare(Util.linksOf(html).length, 2)
        compare(Util.linksOf(html)[0], "https://example.invalid/a?b=1&c=2")
        compare(Util.linksOf("").length, 0)
    }
    function test_only_web_addresses_count_and_none_twice() {
        const html = '<a href="javascript:x">a</a> <a href="https://e.invalid/">a</a> <a href="https://e.invalid/">b</a> <a href="mailto:a@e.invalid">m</a>'
        compare(Util.linksOf(html).length, 1)
    }
    function test_links_get_a_colour_and_the_text_is_kept() {
        const out = Util.linkColored('see <a href="https://e.invalid/">the <b>page</b></a>, ok', "#336699")
        compare(out, 'see <a href="https://e.invalid/"><font color="#336699">the <b>page</b></font></a>, ok')
        compare(Util.linkColored("no link", "#000000"), "no link")
    }
    function test_text_without_a_link_is_untouched_by_the_colouring() {
        const html = "<b>bold</b> &lt;a href=&quot;x&quot;&gt;"
        compare(Util.linkColored(html, "#123456"), html)
    }
    function test_text_colours_stay_readable_on_the_bubble() {
        // The palette's green on a dark bubble (P11: hard to read in the dark theme).
        const html = 'a <span style="color:#107c10">green</span> and <span style="color:#d13438">red</span>'
        for (const bg of ["#2b2b2b", "#1f1f1f", "#ffffff", "#0f6cbd"]) {
            const out = Util.paletteReadable(html, bg)
            const colours = out.match(/color:#[0-9a-f]{6}/g).map(c => c.slice(6))
            compare(colours.length, 2)
            for (const c of colours)
                verify(Themes.contrast(c, bg) >= 4.5, c + " on " + bg)
            compare(out.replace(/#[0-9a-f]{6}/g, ""), html.replace(/#[0-9a-f]{6}/g, ""))
        }
        compare(Util.paletteReadable('<span style="color:#107c10">g</span>', "#ffffff"), '<span style="color:#107c10">g</span>',
            "a colour that is readable already is kept")
    }
    function test_short_text() {
        compare(Util.shortText("  a   b\n c ", 20), "a b c")
        compare(Util.shortText("abcdefghij", 5), "abcd…")
        compare(Util.shortText("", 5), "")
    }
}
