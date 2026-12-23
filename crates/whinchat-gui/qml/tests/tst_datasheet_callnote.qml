import QtQuick
import QtTest
import eu.whinchat.app
import "../"

// A row of the data sheet shows the note of its feature (`sheet-note-<feature>`) when there is
// one: the calls row says who sees which address; a feature without a note shows none.
Item {
    id: scene
    width: 800; height: 900
    function row(feature) {
        return { feature: feature, hosts: "cloud.example.invalid", categories: "metadata",
                 thirdParty: false, optional: true, enabled: true }
    }
    Component { id: rowComponent; DataSheetRow { width: 560 } }

    TestCase {
        name: "DataSheetCallNote"; when: windowShown
        function init() { App.language = "en"; App.init() }
        function notes(item) {
            let found = []
            for (const c of item.children) {
                if (c instanceof Txt && c.visible && c.text.indexOf("Who sees which address") === 0) found.push(c)
                found = found.concat(notes(c))
            }
            return found
        }
        function test_the_calls_row_says_who_sees_which_address() {
            const r = createTemporaryObject(rowComponent, scene, { model: scene.row("calls"), accountId: "talk:alpha" })
            const n = notes(r)
            compare(n.length, 1)
            verify(n[0].text.indexOf("default route") >= 0)
            verify(n[0].text.indexOf("TURN relay") >= 0)
        }
        function test_a_feature_without_a_note_shows_none() {
            const r = createTemporaryObject(rowComponent, scene, { model: scene.row("messages"), accountId: "talk:alpha" })
            compare(notes(r).length, 0)
        }
    }
}
