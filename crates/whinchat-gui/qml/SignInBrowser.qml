import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Browser step: open the page, then paste the address the browser ended up on.
ColumnLayout {
    spacing: Theme.s4

    Txt {
        text: App.tr("sign-in-browser-intro", App.revision)
        Layout.fillWidth: true
    }
    LinkBox {
        url: App.signInUrl
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("sign-in-address-label", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    InputField {
        id: address
        glyph: "link"
        placeholderText: App.tr("sign-in-address-placeholder", App.revision)
        Accessible.name: App.tr("sign-in-address-label", App.revision)
        Layout.fillWidth: true
        Layout.topMargin: -Theme.s3
        onAccepted: if (text.trim() !== "") App.completeSignIn(text.trim())
    }
    Txt {
        text: App.tr("sign-in-browser-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    AppButton {
        kind: "primary"
        text: App.tr("sign-in-continue", App.revision)
        enabled: address.text.trim() !== ""
        onClicked: App.completeSignIn(address.text.trim())
    }
}
