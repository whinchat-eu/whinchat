import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Full-page sign-in. Shows the step that matches App.signInState.
Rectangle {
    id: root
    property bool canGoBack: false
    property string kind: "personal"
    property string backend: ""
    signal closed

    readonly property string step: App.signInState
    // The browser step runs in a window of the app; pasting an address stays as the fallback.
    property bool manualAddress: false
    readonly property bool inWindow: step === "browser" && !manualAddress
    // Nextcloud Talk: the service decides when the person is done; nothing is pasted back.
    readonly property bool loginFlow: (Util.parse(App.backendsJson).find(b => b.id === App.signInBackend) || { needsServer: false }).needsServer
    // "step": a sign-in that asks for one input after the other (Telegram).
    readonly property bool idle: step !== "waiting" && step !== "browser" && step !== "failed" && step !== "step"

    color: Theme.canvas

    // Single sign-on: the page opens in the system browser by itself, once.
    property bool openOnWait: false
    onStepChanged: {
        if (step !== "browser")
            manualAddress = false
        if (step === "waiting" && openOnWait && App.signInCode === "") {
            openOnWait = false
            if (/^https?:\/\//.test(App.signInUrl))
                Qt.openUrlExternally(App.signInUrl)
        }
        if (step === "idle" || step === "failed")
            openOnWait = false
    }

    ColumnLayout {
        anchors.fill: parent
        visible: root.inWindow
        spacing: 0

        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Theme.s3
            spacing: Theme.s3
            AppButton {
                kind: "ghost"
                glyph: "caret-left"
                text: App.tr("sign-in-back", App.revision)
                // Back in the page's history; at the first page back to the choice.
                onClicked: web.item && web.item.canGoBack ? web.item.goBack() : App.cancelSignIn()
            }
            Brand {
                size: Theme.px(32)
            }
            Txt {
                text: App.tr("sign-in-window-title", App.revision)
                font.bold: true
                font.pixelSize: Theme.fontLarge
                Layout.fillWidth: true
                elide: Text.ElideRight
                Accessible.role: Accessible.Heading
            }
            AppButton {
                kind: "ghost"
                glyph: "link"
                text: App.tr(root.loginFlow ? "sign-in-browser-instead" : "sign-in-address-instead", App.revision)
                onClicked: root.manualAddress = true
            }
            AppButton {
                kind: "ghost"
                glyph: "x"
                text: App.tr("sign-in-cancel", App.revision)
                onClicked: App.cancelSignIn()
            }
        }
        Loader {
            id: web
            Layout.fillWidth: true
            Layout.fillHeight: true
            active: root.inWindow
            source: "SignInWeb.qml"
            onStatusChanged: if (status === Loader.Error) root.manualAddress = true
        }
    }

    Flickable {
        visible: !root.inWindow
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
                text: root.step === "waiting" ? App.tr(App.signInCode === "" ? "sign-in-browser-title" : "sign-in-code-title", App.revision)
                    : root.step === "browser" ? App.tr("sign-in-browser-title", App.revision)
                    : root.step === "failed" ? App.tr("sign-in-failed-title", App.revision)
                    : root.step === "step" ? App.tr("sign-in-title", App.revision)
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
                onPicked: (backend, kind, browser, server) => {
                    root.backend = backend
                    root.kind = kind
                    App.beginSignIn(backend, kind, browser, server)
                }
                onPasswordPicked: (backend, server, user, password) => {
                    root.backend = backend
                    App.beginPasswordSignIn(backend, server, user, password)
                }
                onSsoPicked: (backend, server, provider) => {
                    root.backend = backend
                    root.openOnWait = true
                    App.beginSsoSignIn(backend, server, provider)
                }
                onStepwisePicked: backend => {
                    root.backend = backend
                    App.beginStepwiseSignIn(backend)
                }
            }
            Txt {
                visible: root.step === "step"
                text: App.tr("sign-in-step-experimental", App.revision)
                color: Theme.muted
                font.pixelSize: Theme.fontSmall
                horizontalAlignment: Text.AlignHCenter
                Layout.fillWidth: true
            }
            SignInStep {
                visible: root.step === "step"
                Layout.fillWidth: true
                onSubmitted: input => App.continueSignIn(input)
                // "resend" is not digits, so Telegram's backend never takes it for a code.
                onResendRequested: App.continueSignIn("resend")
            }
            SignInCode {
                visible: root.step === "waiting"
                Layout.fillWidth: true
                onBrowserRequested: App.beginSignIn(root.backend, root.kind, true, "")
            }
            SignInBrowser {
                visible: root.step === "browser" && root.manualAddress && !root.loginFlow
                Layout.fillWidth: true
            }
            ColumnLayout {
                visible: root.step === "browser" && root.manualAddress && root.loginFlow
                spacing: Theme.s4
                Layout.fillWidth: true
                Txt {
                    text: App.tr("sign-in-login-flow-intro", App.revision)
                    Layout.fillWidth: true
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
                        running: parent.visible && !Theme.reducedMotion
                        palette.dark: Theme.accent
                    }
                    Txt {
                        text: App.tr("sign-in-code-waiting", App.revision)
                        color: Theme.muted
                        Layout.fillWidth: true
                    }
                }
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
                visible: root.step === "waiting" || root.step === "browser" || root.step === "step" || (root.idle && root.canGoBack)
                kind: "ghost"
                glyph: root.idle ? "caret-left" : "x"
                text: App.tr(root.idle ? "sign-in-back" : "sign-in-cancel", App.revision)
                Layout.alignment: Qt.AlignHCenter
                onClicked: root.idle ? root.closed() : App.cancelSignIn()
            }
        }
    }
}
