import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 600; height: 300
    LinkBox { id: box; width: 480 }

    TestCase {
        name: "LinkBox"; when: windowShown
        function init() { App.language = "en"; App.init(); wait(30) }
        function openButton() {
            const walk = it => { for (const c of it.children) { if (c instanceof AppButton && c.glyph === "arrow-square-out") return c; const r = walk(c); if (r) return r } return null }
            return walk(box)
        }

        function test_only_web_and_mail_addresses_can_be_opened() {
            for (const ok of ["https://login.example.invalid/x?a=b", "http://127.0.0.1:1/x", "HTTPS://Login.Example.invalid/", "mailto:a@example.invalid"]) {
                box.url = ok
                verify(box.openable, ok)
                verify(openButton().enabled, ok)
            }
            for (const bad of ["", "javascript:alert(1)", "file:///etc/passwd", "ftp://example.invalid/", "data:text/html,x", "steam://run/1", "//example.invalid/", " https://example.invalid/", "example.invalid"]) {
                box.url = bad
                verify(!box.openable, bad)
                verify(!openButton().enabled, bad)
            }
        }
    }
}
