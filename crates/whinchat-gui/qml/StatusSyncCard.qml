import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Status sync of one account: share its status with the other accounts, follow
// theirs. Both off until the person switches them on. Shows the row of
// AccountsModel it is given (`model`); nothing for an account without a status.
ColumnLayout {
    id: root
    required property var model
    visible: model.capPresence
    spacing: Theme.s2

    Txt {
        text: App.tr("statussync-title", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("statussync-intro", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("statussync-share", App.revision)
        hint: App.tr("statussync-share-hint", App.revision)
        value: root.model.syncOut
        onToggledTo: on => App.setSyncOut(root.model.accountId, on)
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("statussync-follow", App.revision)
        hint: App.tr("statussync-follow-hint", App.revision)
        value: root.model.syncIn
        onToggledTo: on => App.setSyncIn(root.model.accountId, on)
    }
}
