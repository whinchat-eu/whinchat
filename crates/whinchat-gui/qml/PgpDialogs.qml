import QtQuick
import eu.whinchat.app
import "PgpUtil.js" as PgpUtil

// The dialogs the core asks for by itself: the passphrase or PIN of the signing key when a
// message is about to go out.
Item {
    id: root
    readonly property var view: PgpUtil.parse(Pgp.viewJson)
    readonly property var prompt: view.prompt || null

    onPromptChanged: {
        if (prompt && prompt.purpose === "sign") {
            secret.fromCore = true
            secret.ask(prompt.fingerprint, prompt.kind, prompt.wrong === true)
        } else if (!prompt && secret.fromCore && secret.visible) {
            secret.fromCore = false
            secret.close()
        }
    }
    PgpSecretDialog {
        id: secret
    }
}
