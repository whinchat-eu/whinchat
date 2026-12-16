pragma Singleton
import QtQuick
import "Store.js" as Store

// Mock of the DataSheetModel singleton of docs/gui-contract.md (a ListModel plus idAt).
ListModel {
    id: root
    function idAt(row) {
        return row >= 0 && row < count ? String(get(row).feature) : ""
    }
    Component.onCompleted: Store.attach("datasheet", root)
}
