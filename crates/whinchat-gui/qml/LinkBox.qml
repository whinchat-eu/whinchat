import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The page the user must open: address, "open" and "copy" buttons.
ColumnLayout {
    id: root
    property string url

    spacing: Theme.s2

    Txt {
        text: App.tr("sign-in-page-label", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
    }
    TextEdit {
        text: root.url
        readOnly: true
        selectByMouse: true
        wrapMode: TextEdit.WrapAnywhere
        color: Theme.link
        font.family: Theme.fontFamily
        font.pixelSize: Theme.fontBody
        font.underline: true
        Layout.fillWidth: true
        Accessible.name: App.tr("sign-in-page-label", App.revision) + ": " + root.url
    }
    RowLayout {
        spacing: Theme.s2
        AppButton {
            kind: "primary"
            glyph: "arrow-square-out"
            text: App.tr("sign-in-open-page", App.revision)
            onClicked: Qt.openUrlExternally(root.url)
        }
        CopyButton {
            value: root.url
            label: App.tr("sign-in-copy-link", App.revision)
        }
    }
}
