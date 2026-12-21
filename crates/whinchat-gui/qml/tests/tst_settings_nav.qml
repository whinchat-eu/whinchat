import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The settings: categories on the left, the pages of a category as tabs above, and the
// gear at the bottom of the rail that opens them.
Item {
    id: top
    width: 1000; height: 760
    SettingsDialog { id: dialog }
    Rail { id: rail; width: 72; height: 700 }
    SignalSpy { id: gearSpy; target: rail; signalName: "settingsRequested" }

    TestCase {
        name: "SettingsNav"; when: windowShown
        function walk(item, test, out) {
            out = out || []
            for (const c of item.children) {
                if (test(c)) out.push(c)
                walk(c, test, out)
            }
            return out
        }
        function buttons(label) {
            return walk(dialog.contentItem, c => c instanceof ChoiceButton && c.visible && c.label === label)
        }
        function init() {
            App.language = "en"
            App.init()
            dialog.close()
        }

        function test_every_page_is_in_exactly_one_category() {
            const seen = {}
            for (const c of dialog.categories)
                for (const p of c.pages) {
                    verify(!(p in seen), p + " twice")
                    seen[p] = c.id
                }
            for (const p of dialog.pages)
                verify(p in seen, p + " has no category")
            compare(Object.keys(seen).length, dialog.pages.length)
        }

        function test_opening_a_page_selects_its_category_and_shows_its_siblings_as_tabs() {
            dialog.openPage("pgp")
            tryCompare(dialog, "opened", true)
            compare(dialog.category.id, "privacy")
            const cat = buttons(App.tr("settings-cat-privacy", 0))
            compare(cat.length, 1)
            verify(cat[0].on)
            for (const p of ["security", "privacy", "cache", "pgp", "crash"])
                compare(buttons(App.tr("settings-page-" + p, 0)).length, 1, p)
            verify(buttons(App.tr("settings-page-pgp", 0))[0].on)
            verify(walk(dialog.contentItem, c => c.objectName === "settingsTabs")[0].visible)
            compare(buttons(App.tr("settings-page-focus", 0)).length, 0)
        }

        function test_a_category_opens_its_first_page_and_a_tab_switches_the_page() {
            dialog.openPage("general")
            tryCompare(dialog, "opened", true)
            mouseClick(buttons(App.tr("settings-cat-notifications", 0))[0])
            compare(dialog.page, "notifications")
            mouseClick(buttons(App.tr("settings-page-rules", 0))[0])
            compare(dialog.page, "rules")
            compare(dialog.category.id, "notifications")
        }

        function test_a_category_with_one_page_shows_no_tabs() {
            dialog.openPage("appearance")
            tryCompare(dialog, "opened", true)
            compare(dialog.category.id, "appearance")
            // Only the category button carries the name; no tab row repeats it.
            compare(buttons(App.tr("settings-page-appearance", 0)).length, 1)
            compare(walk(dialog.contentItem, c => c.objectName === "settingsTabs")[0].visible, false)
        }

        function test_an_unknown_page_opens_general() {
            dialog.openPage("nope")
            tryCompare(dialog, "opened", true)
            compare(dialog.page, "general")
            compare(dialog.category.id, "general")
        }

        function test_the_gear_at_the_bottom_of_the_rail_asks_for_the_settings() {
            const gear = walk(rail, c => c instanceof IconButton && c.glyph === "gear")
            compare(gear.length, 1)
            gearSpy.clear()
            mouseClick(gear[0])
            compare(gearSpy.count, 1)
        }
    }
}
