import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Accounts that came from an imported settings file and wait for a sign-in
// (`App.placeholdersJson`). Nothing is shown when there are none.
ColumnLayout {
    id: root
    readonly property var list: JSON.parse(App.placeholdersJson || "[]")
    signal signInRequested

    visible: list.length > 0
    spacing: Theme.s2

    Txt {
        text: App.tr("settings-io-placeholders", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("settings-io-placeholder-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Repeater {
        model: root.list
        delegate: Rectangle {
            id: card
            required property var modelData
            Layout.fillWidth: true
            implicitHeight: row.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
            opacity: 0.9
            RowLayout {
                id: row
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s3
                AccountDot {
                    accountColor: card.modelData.color
                    abbr: card.modelData.abbr
                    label: card.modelData.label
                    size: 28
                    showAbbr: true
                }
                Txt {
                    text: card.modelData.label !== "" ? card.modelData.label : card.modelData.backend
                    font.bold: true
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                AppButton {
                    kind: "primary"
                    text: App.tr("settings-io-placeholder-signin", App.revision)
                    onClicked: {
                        App.signInAs(card.modelData.id)
                        root.signInRequested()
                    }
                }
                AppButton {
                    text: App.tr("settings-io-placeholder-remove", App.revision)
                    onClicked: App.removePlaceholder(card.modelData.id)
                }
            }
        }
    }
}
