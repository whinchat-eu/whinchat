import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The page the user must open: address, "open" and "copy" buttons.
ColumnLayout {
    id: root
    property string url
    // Only web and mail addresses go to the system: the page may come from a server, which
    // could name any other scheme (a local file, a handler of some program).
    readonly property bool openable: /^(https?|mailto):/i.test(url)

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
            enabled: root.openable
            onClicked: {
                if (root.openable)
                    Qt.openUrlExternally(root.url)
            }
        }
        CopyButton {
            value: root.url
            label: App.tr("sign-in-copy-link", App.revision)
        }
    }
}
