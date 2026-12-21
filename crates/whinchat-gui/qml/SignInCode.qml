import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Device-code step: big code, the page to open, a way out to the browser flow.
ColumnLayout {
    id: root
    signal browserRequested
    // No device code: the service's page runs in the browser and the program waits for it
    // (single sign-on, Nextcloud's login flow).
    readonly property bool pageOnly: App.signInCode === ""

    spacing: Theme.s4

    Txt {
        text: App.tr(root.pageOnly ? "sign-in-login-flow-intro" : "sign-in-code-intro", App.revision)
        Layout.fillWidth: true
    }
    Rectangle {
        visible: !root.pageOnly
        Layout.fillWidth: true
        implicitHeight: codeColumn.implicitHeight + 2 * Theme.s4
        radius: Theme.radiusL
        color: Theme.card
        border.color: Theme.line
        ColumnLayout {
            id: codeColumn
            anchors.fill: parent
            anchors.margins: Theme.s4
            spacing: Theme.s2
            Txt {
                text: App.tr("sign-in-code-label", App.revision)
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
            }
            TextEdit {
                text: App.signInCode
                readOnly: true
                selectByMouse: true
                color: Theme.text
                font.family: Theme.fontFamily
                font.bold: true
                font.pixelSize: Theme.fontCode
                font.letterSpacing: 6
                Layout.fillWidth: true
                Accessible.name: App.tr("sign-in-code-label", App.revision) + ": " + App.signInCode.split("").join(" ")
            }
            CopyButton {
                value: App.signInCode
                label: App.tr("sign-in-copy-code", App.revision)
            }
        }
    }
    LinkBox {
        url: App.signInUrl
        Layout.fillWidth: true
    }
    RowLayout {
        spacing: Theme.s2
        BusyIndicator {
            implicitWidth: Theme.px(24)
            implicitHeight: Theme.px(24)
            running: !Theme.reducedMotion
            palette.dark: Theme.accent
        }
        Txt {
            text: App.tr("sign-in-code-waiting", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
    }
    AppButton {
        visible: !root.pageOnly
        kind: "ghost"
        Layout.alignment: Qt.AlignHCenter
        text: App.tr("sign-in-switch-browser", App.revision)
        onClicked: root.browserRequested()
    }
}
