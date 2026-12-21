import QtQuick
import QtQuick.Layouts
import QtWebEngine
import eu.whinchat.app

// Asks for the security key (passkey) while the sign-in page waits for it:
// touch the key, enter its PIN, pick an account, or see why it failed.
// The web engine draws nothing of this itself.
Rectangle {
    id: root

    // The WebEngineWebAuthUxRequest of the page, or null.
    property var request: null

    readonly property int state: request ? request.state : -1
    readonly property bool failed: state === WebEngineWebAuthUxRequest.WebAuthUxState.RequestFailed
    readonly property bool needsPin: state === WebEngineWebAuthUxRequest.WebAuthUxState.CollectPin
    readonly property bool needsAccount: state === WebEngineWebAuthUxRequest.WebAuthUxState.SelectAccount
    readonly property bool done: state === WebEngineWebAuthUxRequest.WebAuthUxState.Cancelled
        || state === WebEngineWebAuthUxRequest.WebAuthUxState.Completed

    readonly property string pinProblem: needsPin ? pinProblemKey() : ""

    visible: request !== null && !done
    color: Theme.scrim
    onDoneChanged: if (done) request = null

    function tr(key) {
        return App.tr(key, App.revision)
    }

    function failureKey() {
        const reason = request ? request.requestFailureReason : -1
        const R = WebEngineWebAuthUxRequest.RequestFailureReason
        if (reason === R.Timeout)
            return "webauthn-fail-timeout"
        if (reason === R.KeyNotRegistered)
            return "webauthn-fail-not-registered"
        if (reason === R.SoftPinBlock || reason === R.HardPinBlock)
            return "webauthn-fail-pin-blocked"
        if (reason === R.AuthenticatorRemovedDuringPinEntry)
            return "webauthn-fail-removed"
        return "webauthn-fail-other"
    }

    function pinProblemKey() {
        if (!request || !request.pinRequest)
            return ""
        const E = WebEngineWebAuthUxRequest.PinEntryError
        switch (request.pinRequest.error) {
        case E.WrongPin: return "webauthn-pin-wrong"
        case E.TooShort: return "webauthn-pin-short"
        case E.InternalUvLocked: return "webauthn-pin-locked"
        case E.InvalidCharacters: return "webauthn-pin-invalid"
        case E.SameAsCurrentPin: return "webauthn-pin-same"
        default: return ""
        }
    }

    function submitPin() {
        if (pin.text !== "") {
            request.setPin(pin.text)
            pin.clear()
        }
    }

    // Swallow clicks so the page below stays untouched while the key is asked for.
    MouseArea {
        anchors.fill: parent
        hoverEnabled: true
        onWheel: wheel => wheel.accepted = true
    }

    Rectangle {
        anchors.centerIn: parent
        width: Math.min(parent.width - 2 * Theme.s5, 420)
        height: content.implicitHeight + 2 * Theme.s5
        radius: Theme.radiusL
        color: Theme.card
        border.width: 1
        border.color: Theme.line

        ColumnLayout {
            id: content
            anchors.fill: parent
            anchors.margins: Theme.s5
            spacing: Theme.s4

            Txt {
                text: root.tr("webauthn-title")
                font.bold: true
                font.pixelSize: Theme.fontLarge
                Layout.fillWidth: true
                Accessible.role: Accessible.Heading
            }

            // Touch the key (also while it is not plugged in yet).
            ColumnLayout {
                visible: !root.failed && !root.needsPin && !root.needsAccount
                spacing: Theme.s2
                Layout.fillWidth: true
                Txt {
                    text: root.tr("webauthn-touch")
                    Layout.fillWidth: true
                }
                Txt {
                    text: root.tr("webauthn-touch-hint")
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
            }

            // PIN of the key.
            ColumnLayout {
                visible: root.needsPin
                spacing: Theme.s2
                Layout.fillWidth: true
                Txt {
                    text: root.tr("webauthn-pin-intro")
                    Layout.fillWidth: true
                }
                InputField {
                    id: pin
                    echoMode: TextInput.Password
                    placeholderText: root.tr("webauthn-pin-label")
                    Accessible.name: root.tr("webauthn-pin-label")
                    Layout.fillWidth: true
                    onAccepted: root.submitPin()
                    onVisibleChanged: if (visible) forceActiveFocus()
                }
                Txt {
                    visible: root.pinProblem !== ""
                    text: root.pinProblem !== "" ? root.tr(root.pinProblem) : ""
                    color: Theme.danger
                    Layout.fillWidth: true
                    Accessible.role: Accessible.AlertMessage
                }
                Txt {
                    visible: root.needsPin && request.pinRequest.remainingAttempts > 0
                    text: root.needsPin ? App.trArgs("webauthn-pin-attempts",
                        JSON.stringify({ n: request.pinRequest.remainingAttempts }), App.revision) : ""
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
            }

            // Several accounts on the key.
            ColumnLayout {
                visible: root.needsAccount
                spacing: Theme.s2
                Layout.fillWidth: true
                Txt {
                    text: root.tr("webauthn-account-intro")
                    Layout.fillWidth: true
                }
                Repeater {
                    model: root.needsAccount ? root.request.userNames : []
                    AppButton {
                        required property string modelData
                        text: modelData
                        Layout.fillWidth: true
                        onClicked: root.request.setSelectedAccount(modelData)
                    }
                }
            }

            // The key did not work.
            Txt {
                visible: root.failed
                text: root.failed ? root.tr(root.failureKey()) : ""
                color: Theme.danger
                Layout.fillWidth: true
                Accessible.role: Accessible.AlertMessage
            }

            RowLayout {
                spacing: Theme.s2
                Layout.alignment: Qt.AlignRight
                AppButton {
                    kind: "ghost"
                    text: root.tr("sign-in-cancel")
                    onClicked: root.request.cancel()
                }
                AppButton {
                    visible: root.failed
                    kind: "primary"
                    glyph: "arrow-clockwise"
                    text: root.tr("sign-in-try-again")
                    onClicked: root.request.retry()
                }
                AppButton {
                    visible: root.needsPin
                    kind: "primary"
                    text: root.tr("sign-in-continue")
                    enabled: pin.text !== ""
                    onClicked: root.submitPin()
                }
            }
        }
    }
}
