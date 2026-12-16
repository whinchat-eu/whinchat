import QtQuick
import QtTest
import eu.whinchat.app
import "../"

TestCase {
    name: "Util"
    function test_times() {
        compare(Util.shortTime(0), "")
        compare(Util.clockTime(0), "")
        verify(Util.shortTime(Date.now()) !== "")
        verify(Util.clockTime(Date.now()) !== "")
        verify(Util.shortTime(Date.now() - 30 * 86400000) !== "")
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
}
