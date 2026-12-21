import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// "Managed by your organisation" under a setting the policy fixes; nothing for any other.
Txt {
    id: root
    property string lockKey
    readonly property var lock: Util.policyLock(App.policyJson, lockKey)
    objectName: "policyNote"
    visible: lock !== null
    text: lock ? App.trArgs("policy-managed", JSON.stringify({ file: lock.source }), App.revision) : ""
    color: Theme.muted
    font.pixelSize: Theme.fontSmall
    Layout.fillWidth: true
}
