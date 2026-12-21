import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

Item {
    width: 120; height: 600
    Rail { id: rail; anchors.fill: parent }

    TestCase {
        name: "Rail"; when: windowShown
        function init() { App.language = "en"; App.init(); wait(50) }
        function items() {
            const out = []
            const walk = it => { for (const c of it.children) { if (c instanceof RailItem) out.push(c); walk(c) } }
            walk(rail)
            return out
        }
        function item(label) { return items().find(i => i.label === label) }

        function test_all_and_areas() {
            compare(items().map(i => i.label).join("|"), "All|Work|Private")
            verify(item("All").selected, "All is selected at first")
            compare(item("All").unread, App.allUnread)
            verify(item("All").unread > 0)
            compare(item("Work").unread, 2, "muted conversations do not count")
        }
        function test_choosing_an_area_filters() {
            mouseClick(item("Work"))
            compare(App.currentArea, "w")
            verify(item("Work").selected)
            verify(!item("All").selected)
            mouseClick(item("All"))
            compare(App.currentArea, "")
            item("Private").forceActiveFocus()
            keyClick(Qt.Key_Space)
            compare(App.currentArea, "p", "operable from the keyboard")
            keyClick(Qt.Key_Return)
            compare(App.currentArea, "p")
        }
        function test_names_for_assistive_technology() {
            verify(item("Private").Accessible.name.startsWith("Private"))
            verify(item("All").Accessible.name.indexOf("unread") > 0, "the unread count is part of the name")
            compare(item("Work").Accessible.role, Accessible.RadioButton)
        }
        function test_area_management_through_the_app() {
            const id = App.createArea("  Hobby ")
            verify(id !== "")
            wait(50)
            verify(item("Hobby"))
            App.renameArea(id, "Club")
            wait(50)
            verify(item("Club") && !item("Hobby"))
            App.selectArea(id)
            App.deleteArea(id)
            wait(50)
            compare(App.currentArea, "", "deleting the selected area goes back to All")
            verify(!item("Club"))
            compare(App.createArea("   "), "")
        }
    }
}
