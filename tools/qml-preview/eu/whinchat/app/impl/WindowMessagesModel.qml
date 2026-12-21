import QtQuick

// Mock of the WindowMessagesModel of docs/gui-contract.md (a ListModel plus idAt and attach).
// `rows` is what the window shows; a test sets it.
ListModel {
    id: root
    property int windowId: 0
    function idAt(row) {
        return row >= 0 && row < count ? String(get(row).id) : ""
    }
    function attach(id) {
        windowId = id
    }
    function setRows(items) {
        clear()
        items.forEach(i => append(i))
    }
}
