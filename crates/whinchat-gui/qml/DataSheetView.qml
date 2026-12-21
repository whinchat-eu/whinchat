import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The data sheet of one account (`DataSheetModel`): what leaves the device, where to.
SettingsPage {
    id: root
    property string accountId
    property string accountLabel
    signal back

    function show(id, label) {
        accountId = id
        accountLabel = label
        App.loadDataSheet(id)
    }

    title: App.trArgs("sheet-title", JSON.stringify({ account: accountLabel }), App.revision)

    AppButton {
        kind: "ghost"
        glyph: "caret-left"
        text: App.tr("settings-page-privacy", App.revision)
        onClicked: root.back()
    }
    Txt {
        text: App.tr("sheet-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Repeater {
        model: DataSheetModel
        delegate: DataSheetRow {
            accountId: root.accountId
            Layout.fillWidth: true
        }
    }
}
