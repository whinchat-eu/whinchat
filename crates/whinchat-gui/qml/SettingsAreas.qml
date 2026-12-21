import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Areas group accounts (Work, Private, ...). Which account belongs to which area is
// set in the account's settings.
SettingsPage {
    id: root
    title: App.tr("settings-page-areas", App.revision)

    function closePopups() {
        dialogs.close()
    }

    Txt {
        text: App.tr("areas-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Repeater {
        model: AreasModel
        delegate: Rectangle {
            id: card
            required property string areaId
            required property string name
            required property int unread
            required property int accountCount
            Layout.fillWidth: true
            implicitHeight: line.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
            RowLayout {
                id: line
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s3
                ColumnLayout {
                    spacing: 0
                    Layout.fillWidth: true
                    Layout.alignment: Qt.AlignVCenter
                    Txt {
                        text: card.name
                        font.bold: true
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                    Txt {
                        text: App.trArgs("area-accounts", JSON.stringify({ n: card.accountCount }), App.revision)
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                }
                AppButton {
                    text: App.tr("area-rename", App.revision)
                    Accessible.name: App.trArgs("area-rename-named", JSON.stringify({ name: card.name }), App.revision)
                    onClicked: dialogs.rename(card.areaId, card.name)
                }
                AppButton {
                    text: App.tr("area-delete", App.revision)
                    Accessible.name: App.trArgs("area-delete-named", JSON.stringify({ name: card.name }), App.revision)
                    onClicked: dialogs.remove(card.areaId, card.name)
                }
            }
        }
    }
    AppButton {
        glyph: "plus"
        text: App.tr("area-add", App.revision)
        onClicked: dialogs.add()
    }
    AreaDialogs {
        id: dialogs
    }
}
