import QtQuick
import QtQuick.Controls
import QtTest
import eu.whinchat.app
import "../"

// Menus are as wide as their widest entry, so a long German or French entry is not cut (P11:
// "Link zu example.invalid kopier…"), and never wider than the window.
Item {
    id: top
    width: 800; height: 600

    AppMenu {
        id: menu
        MenuItem { text: "Short" }
        MenuItem { id: wide; text: "Copier le lien vers example.invalid/une/adresse/assez/longue" }
        MenuItem { id: hidden; visible: false; height: 0; text: "x".repeat(300) }
    }

    TestCase {
        name: "AppMenu"; when: windowShown
        function cleanup() { menu.close() }
        function test_the_widest_visible_entry_fits() {
            menu.popup(10, 10)
            tryVerify(() => menu.opened)
            verify(menu.width >= wide.implicitWidth, menu.width + " < " + wide.implicitWidth)
            verify(menu.width <= top.width, "a hidden entry does not widen it past the window")
        }
        function test_never_wider_than_the_window() {
            hidden.visible = true
            menu.popup(10, 10)
            tryVerify(() => menu.opened)
            verify(menu.width <= top.width, String(menu.width))
            hidden.visible = false
        }
    }
}
