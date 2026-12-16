import QtQuick
import eu.whinchat.app

// The dialogs to add, rename and delete an area; used by the rail and the settings.
Item {
    id: root

    function add() {
        prompt.mode = "add"
        prompt.ask("")
    }
    function rename(areaId, name) {
        prompt.mode = "rename"
        prompt.areaId = areaId
        prompt.ask(name)
    }
    function remove(areaId, name) {
        confirm.areaId = areaId
        confirm.areaName = name
        confirm.open()
    }
    function close() {
        prompt.close()
        confirm.close()
    }

    PromptDialog {
        id: prompt
        property string mode: "add"
        property string areaId
        title: App.tr(mode === "add" ? "area-add-title" : "area-rename-title", App.revision)
        label: App.tr("area-name-label", App.revision)
        okText: App.tr(mode === "add" ? "area-add" : "area-rename-ok", App.revision)
        suggestions: mode === "add" ? [App.tr("core-area-suggest-work", App.revision),
                                       App.tr("core-area-suggest-private", App.revision)] : []
        onAccepted: text => mode === "add" ? App.createArea(text) : App.renameArea(areaId, text)
    }
    ConfirmDialog {
        id: confirm
        property string areaId
        property string areaName
        title: App.tr("area-delete-title", App.revision)
        message: App.trArgs("area-delete-text", JSON.stringify({ name: areaName }), App.revision)
        confirmText: App.tr("area-delete", App.revision)
        danger: true
        onConfirmed: App.deleteArea(areaId)
    }
}
