import QtQuick
import QtTest
import eu.whinchat.app
import "../"
import "../PanicKeys.js" as PanicKeys

// The global shortcuts of the real Main.qml: no two share a chord, and every chord a person can pick
// as the panic key (a letter, a digit or F1 to F12 with modifiers) that the app itself uses is
// refused by PanicKeys.js. The panic shortcut is an application shortcut and would win over them.
Item {
    width: 400; height: 400
    Main { id: win; visible: false }

    TestCase {
        name: "ShortcutsMain"; when: windowShown

        // Every Shortcut below `root` (also those that an Instantiator makes), as { chord, context, owner }.
        function shortcuts(root) {
            const out = []
            const seen = new Set()
            const add = o => {
                if (o.sequences !== undefined && o.context !== undefined && o.nativeText !== undefined) {
                    // `sequence` is one chord, `sequences` a list; the one that is set counts.
                    const chords = o.sequence !== undefined && String(o.sequence) !== "" ? [String(o.sequence)] : Array.from(o.sequences).map(String)
                    for (const q of chords)
                        out.push({ chord: q, context: o.context, obj: o })
                }
            }
            const walk = it => {
                if (!it || seen.has(it)) return
                seen.add(it)
                add(it)
                if (typeof it.count === "number" && typeof it.objectAt === "function")
                    for (let i = 0; i < it.count; i++) walk(it.objectAt(i))
                for (const key of ["children", "data", "contentData", "contentChildren"]) {
                    const list = it[key]
                    if (list && typeof list.length === "number")
                        for (let i = 0; i < list.length; i++) walk(list[i])
                }
                if (it.contentItem) walk(it.contentItem)
            }
            walk(root)
            return out
        }
        function keyOf(chord) { return chord.split("+").pop() }

        function test_no_two_shortcuts_of_the_main_window_share_a_chord() {
            const list = shortcuts(win)
            verify(list.length > 30, "found the shortcuts: " + list.length)
            const seen = {}
            for (const s of list) {
                // Two shortcuts of one chord may exist when their conditions never hold together
                // (Ctrl+Shift+N has one condition only); a repeat is a conflict in every other case.
                verify(seen[s.chord] === undefined, "chord twice: " + s.chord)
                seen[s.chord] = true
            }
        }
        function test_the_chords_the_app_uses_are_refused_as_the_panic_key() {
            const letter = /^([A-Z0-9]|F([1-9]|1[0-2]))$/
            const panic = String(Privacy.view.panicShortcut)
            let checked = 0
            for (const s of shortcuts(win)) {
                if (s.chord === panic || !letter.test(keyOf(s.chord)))
                    continue
                checked++
                verify(PanicKeys.isReserved(s.chord), s.chord + " is used by Main.qml but not refused as the panic key")
            }
            verify(checked >= 20, "checked " + checked)
        }
        function test_the_panic_shortcut_is_an_application_shortcut_and_calls_are_too() {
            for (const s of shortcuts(win)) {
                if (s.chord === String(Privacy.view.panicShortcut) || s.chord.indexOf("Ctrl+Alt+") === 0 && letterKey(s.chord))
                    compare(s.context, Qt.ApplicationShortcut, s.chord)
            }
        }
        function letterKey(chord) { return /^[A-Z]$/.test(keyOf(chord)) }
    }
}
