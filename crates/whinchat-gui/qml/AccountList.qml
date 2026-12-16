import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Signed-in accounts with a sign-out button each, and an "add account" button.
ColumnLayout {
    id: root
    signal addRequested

    readonly property var accounts: Util.parse(App.accountsJson)

    spacing: Theme.s2

    Txt {
        text: App.tr("accounts-title", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.fillWidth: true
    }
    Repeater {
        model: root.accounts
        delegate: RowLayout {
            id: row
            required property var modelData
            Layout.fillWidth: true
            spacing: Theme.s3
            Accessible.role: Accessible.ListItem
            Accessible.name: modelData.name + ", " + kindText

            readonly property string kindText: App.tr(modelData.kind === "work" ? "account-kind-work" : "account-kind-personal", App.revision)

            Avatar {
                name: row.modelData.name
                presence: row.modelData.presence || ""
                ringColor: Theme.card
                size: 40
            }
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 0
                Txt {
                    text: row.modelData.name
                    font.bold: true
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                RowLayout {
                    spacing: Theme.s1
                    Icon {
                        visible: row.modelData.active
                        name: "check"
                        size: 14
                        color: Theme.success
                    }
                    Txt {
                        text: row.kindText + (row.modelData.active ? " · " + App.tr("accounts-active", App.revision) : "")
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                    }
                }
            }
            IconButton {
                glyph: "sign-out"
                tip: App.trArgs("accounts-sign-out-named", JSON.stringify({ name: row.modelData.name }), App.revision)
                onClicked: App.signOut(row.modelData.id)
            }
        }
    }
    AppButton {
        glyph: "plus"
        text: App.tr("accounts-add", App.revision)
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        onClicked: root.addRequested()
    }
}
