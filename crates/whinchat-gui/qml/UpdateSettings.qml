import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The opt-in of the update check, with a plain statement of what is sent.
Rectangle {
    id: root
    signal dataSheetRequested

    implicitHeight: col.implicitHeight + 2 * Theme.s3
    radius: Theme.radiusM
    color: Theme.card
    border.color: Theme.line

    ColumnLayout {
        id: col
        anchors.fill: parent
        anchors.margins: Theme.s3
        spacing: Theme.s2
        Txt {
            text: App.tr("update-title", App.revision)
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.Heading
        }
        Txt {
            text: App.tr("update-intro", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Txt {
            text: App.tr("update-sent", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        SwitchRow {
            Layout.fillWidth: true
            label: App.tr("update-switch", App.revision)
            hint: App.tr("update-switch-hint", App.revision)
            value: App.checkUpdates
            enabled: Util.policyLock(App.policyJson, "check_updates") === null
            onToggledTo: on => App.setCheckUpdates(on)
        }
        PolicyNote { lockKey: "check_updates" }
        AppButton {
            text: App.tr("update-data-sheet", App.revision)
            onClicked: root.dataSheetRequested()
        }
    }
}
