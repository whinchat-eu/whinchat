import QtQuick
import eu.whinchat.app

// Data categories (comma separated keys) as words; an unknown key is shown as it is.
Txt {
    id: root
    property string categories

    function word(key) {
        const t = App.tr("category-" + key, App.revision)
        return t === "category-" + key ? key : t
    }
    text: Util.splitList(categories).map(word).join(", ")
}
