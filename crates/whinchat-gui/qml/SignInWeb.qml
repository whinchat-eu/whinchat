import QtQuick
import QtQuick.Layouts
import QtWebEngine
import eu.whinchat.app

// The sign-in page inside the app. It watches the navigation and, when the
// service redirects to the return address, takes the answer from there
// before the page can remove it, and hands it to the core.
Item {
    id: root

    readonly property var returnAddresses: [
        "https://teams.live.com/v2/authv2",
        "https://teams.cloud.microsoft/v2/authv2"
    ]
    readonly property bool loading: view.loading
    readonly property bool canGoBack: view.canGoBack

    function goBack() {
        view.goBack()
    }

    function isReturnAddress(address) {
        for (const prefix of returnAddresses) {
            if (address.indexOf(prefix) === 0)
                return true
        }
        return false
    }

    // Nothing of the sign-in stays on disk: no cookies, no cache.
    WebEngineProfilePrototype {
        id: signInProfile
        storageName: ""
    }

    WebEngineView {
        id: view
        anchors.fill: parent
        url: App.signInUrl
        profile: signInProfile.instance()
        onNavigationRequested: request => {
            const address = request.url.toString()
            if (root.isReturnAddress(address)) {
                request.action = WebEngineNavigationRequest.IgnoreRequest
                App.completeSignIn(address)
            }
        }
        onWebAuthUxRequested: request => keyDialog.request = request
    }

    WebAuthnDialog {
        id: keyDialog
        anchors.fill: parent
    }
}
