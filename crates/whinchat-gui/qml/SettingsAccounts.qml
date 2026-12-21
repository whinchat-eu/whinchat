import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The accounts: the list (add, open one) and the settings of one account.
Item {
    id: root
    property string accountId: ""
    signal addRequested
    signal dataSheetRequested(string accountId)

    function show(id) {
        accountId = id || ""
    }
    function exists(id) {
        for (let i = 0; i < AccountsModel.rowCount(); i++)
            if (AccountsModel.idAt(i) === id)
                return true
        return false
    }
    function closePopups() {
        security.close()
        for (let i = 0; i < details.count; i++)
            if (details.itemAt(i).item)
                details.itemAt(i).item.closePopups()
    }

    // An account that was removed leaves its page.
    Connections {
        target: AccountsModel
        function onRowsRemoved() {
            if (root.accountId !== "" && !root.exists(root.accountId))
                root.accountId = ""
        }
    }
    SecurityDialog {
        id: security
    }

    SettingsPage {
        anchors.fill: parent
        visible: root.accountId === ""
        title: App.tr("settings-page-accounts", App.revision)

        Repeater {
            model: AccountsModel
            delegate: AccountRow {
                id: row
                Layout.fillWidth: true
                onActivated: root.accountId = model.accountId
                onSecurityRequested: security.show(model.accountId, "", model.label)
            }
        }
        PlaceholderList {
            Layout.fillWidth: true
            onSignInRequested: root.addRequested()
        }
        AppButton {
            glyph: "plus"
            kind: "primary"
            text: App.tr("accounts-add", App.revision)
            onClicked: root.addRequested()
        }
    }
    Repeater {
        id: details
        model: AccountsModel
        delegate: Loader {
            id: loader
            required property var model
            anchors.fill: parent
            active: model.accountId === root.accountId
            visible: active
            sourceComponent: AccountDetail {
                model: loader.model
                onBack: root.accountId = ""
                onDataSheetRequested: id => root.dataSheetRequested(id)
            }
        }
    }
}
