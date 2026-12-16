import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Full-page sign-in. Shows the step that matches App.signInState.
Rectangle {
    id: root
    property bool canGoBack: false
    property string kind: "personal"
    signal closed

    readonly property string step: App.signInState
    readonly property bool idle: step !== "waiting" && step !== "browser" && step !== "failed"

    color: Theme.canvas

    Flickable {
        anchors.fill: parent
        contentHeight: Math.max(height, card.implicitHeight + 2 * Theme.s6)
        boundsBehavior: Flickable.StopAtBounds
        clip: true

        ColumnLayout {
            id: card
            width: Math.min(parent.width - 2 * Theme.s5, 480)
            anchors.horizontalCenter: parent.horizontalCenter
            y: Math.max(Theme.s6, (parent.height - implicitHeight) / 2)
            spacing: Theme.s4

            Brand {
                Layout.alignment: Qt.AlignHCenter
            }
            Txt {
                text: root.step === "waiting" ? App.tr("sign-in-code-title", App.revision)
                    : root.step === "browser" ? App.tr("sign-in-browser-title", App.revision)
                    : root.step === "failed" ? App.tr("sign-in-failed-title", App.revision)
                    : App.tr("sign-in-title", App.revision)
                font.bold: true
                font.pixelSize: Theme.fontTitle
                horizontalAlignment: Text.AlignHCenter
                Layout.fillWidth: true
                Accessible.role: Accessible.Heading
            }
            Txt {
                visible: root.idle
                text: App.tr("sign-in-subtitle", App.revision)
                color: Theme.muted
                horizontalAlignment: Text.AlignHCenter
                Layout.fillWidth: true
            }
            SignInChoose {
                visible: root.idle
                Layout.fillWidth: true
                onPicked: (kind, browser) => {
                    root.kind = kind
                    App.beginSignIn(kind, browser)
                }
            }
            SignInCode {
                visible: root.step === "waiting"
                Layout.fillWidth: true
                onBrowserRequested: App.beginSignIn(root.kind, true)
            }
            SignInBrowser {
                visible: root.step === "browser"
                Layout.fillWidth: true
            }
            ColumnLayout {
                visible: root.step === "failed"
                spacing: Theme.s3
                Layout.fillWidth: true
                Txt {
                    text: App.tr("sign-in-failed-hint", App.revision)
                    color: Theme.danger
                    horizontalAlignment: Text.AlignHCenter
                    Layout.fillWidth: true
                    Accessible.role: Accessible.AlertMessage
                }
                AppButton {
                    kind: "primary"
                    glyph: "arrow-clockwise"
                    text: App.tr("sign-in-try-again", App.revision)
                    Layout.alignment: Qt.AlignHCenter
                    onClicked: App.cancelSignIn()
                }
            }
            AppButton {
                visible: root.step === "waiting" || root.step === "browser" || (root.idle && root.canGoBack)
                kind: "ghost"
                glyph: root.idle ? "caret-left" : "x"
                text: App.tr(root.idle ? "sign-in-back" : "sign-in-cancel", App.revision)
                Layout.alignment: Qt.AlignHCenter
                onClicked: root.idle ? root.closed() : App.cancelSignIn()
            }
        }
    }
}
