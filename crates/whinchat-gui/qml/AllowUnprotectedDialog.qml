import QtQuick
import eu.whinchat.app

// The strong warning before an account may use an unprotected connection.
ConfirmDialog {
    id: root
    property string accountId
    property string accountLabel

    function ask(id, label) {
        accountId = id
        accountLabel = label
        open()
    }

    title: App.tr("unprotected-warn-title", App.revision)
    message: App.trArgs("unprotected-warn-text", JSON.stringify({ account: accountLabel }), App.revision)
    confirmText: App.tr("unprotected-allow-anyway", App.revision)
    danger: true
    onConfirmed: App.setAllowUnprotected(accountId, true)
}
