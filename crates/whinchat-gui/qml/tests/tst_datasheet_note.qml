import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// A data-sheet row with a note shows the note instead of "nothing is sent" (Matrix read receipts).
Item {
    width: 600; height: 400
    DataSheetRow {
        id: plain; width: 560; accountId: "a"
        model: ({ feature: "read-receipts", hosts: "chat.example.invalid", categories: "presence", thirdParty: false, optional: true, enabled: false })
    }
    DataSheetRow {
        id: noted; width: 560; y: 200; accountId: "m"
        model: ({ feature: "read-receipts", hosts: "matrix.example.invalid", categories: "presence", thirdParty: false, optional: true, enabled: false,
                  note: "sheet-note-matrix-read-receipts" })
    }

    TestCase {
        name: "DataSheetNote"; when: windowShown
        function init() { App.language = "en"; App.init(); wait(30) }
        function hintOf(row) {
            const walk = it => { for (const c of it.children) { if (c instanceof SwitchRow) return c; const r = walk(c); if (r) return r } return null }
            return walk(row).hint
        }

        function test_the_note_replaces_the_general_hint() {
            compare(hintOf(plain), App.tr("sheet-optional-hint", 0))
            verify(hintOf(plain).indexOf("nothing is sent") >= 0, hintOf(plain))
            const t = hintOf(noted)
            verify(t.indexOf("other people do not see what you have read") >= 0, t)
            verify(t.indexOf("homeserver still stores your read position") >= 0, t)
            verify(t.indexOf("nothing is sent") < 0, t)
        }
    }
}
