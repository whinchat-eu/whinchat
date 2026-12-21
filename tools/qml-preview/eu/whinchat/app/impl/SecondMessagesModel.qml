pragma Singleton
import QtQuick
import "Store.js" as Store

// Mock of the SecondMessagesModel singleton of docs/gui-contract.md (a ListModel plus idAt).
ListModel {
    id: root
    function idAt(row) {
        return row >= 0 && row < count ? String(get(row).id) : ""
    }
    Component.onCompleted: Store.attach("messages2", root)
}
