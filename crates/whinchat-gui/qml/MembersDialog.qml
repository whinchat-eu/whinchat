import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The people of a conversation with the verification state of their keys (a shield with a
// check mark for verified people) and a button to verify one by comparing emoji. What it
// shows follows App.membersJson (docs/gui-contract.md); `verifyRequested` asks the window
// to open the verification dialog for that person.
AppDialog {
    id: root
    property string accountId: ""
    property string convId: ""
    readonly property var view: Util.parseObject(App.membersJson) || { state: "idle", account: "", conversation: "", members: [], truncated: false, error: "" }
    // Only the answer for this conversation counts.
    readonly property bool mine: view.account === accountId && view.conversation === convId
    readonly property string phase: mine ? view.state : "loading"
    readonly property var members: mine ? view.members : []
    signal verifyRequested(string accountId, string personId)

    title: App.tr("members-title", App.revision)
    preferredWidth: Theme.px(480)

    function show(account, conv) {
        accountId = account
        convId = conv
        App.loadMembers(account, conv)
        open()
    }
    onClosed: App.closeMembers()

    Txt {
        visible: root.phase === "ready" && root.members.length > 0
        text: App.tr("members-intro", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        visible: root.phase === "loading"
        text: App.tr("members-loading", App.revision)
        Layout.fillWidth: true
    }
    Txt {
        visible: root.phase === "failed"
        text: App.tr("members-failed", App.revision)
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    Txt {
        visible: root.phase === "failed" && root.view.error !== ""
        text: root.view.error
        color: Theme.danger
        Layout.fillWidth: true
    }
    Txt {
        visible: root.phase === "ready" && !!root.view.truncated
        text: App.tr("members-truncated", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        visible: root.phase === "ready" && root.members.length === 0
        text: App.tr("members-empty", App.revision)
        Layout.fillWidth: true
    }
    Repeater {
        model: root.phase === "ready" ? root.members : []
        delegate: RowLayout {
            id: row
            required property var modelData
            readonly property bool verified: modelData.verification === "verified"
            readonly property bool plain: modelData.verification === "notApplicable"
            spacing: Theme.s3
            Layout.fillWidth: true
            Icon {
                visible: !row.plain
                name: row.verified ? "shield-check" : "shield"
                size: Theme.px(22)
                color: row.verified ? Theme.success : Theme.muted
                Accessible.role: Accessible.StaticText
                Accessible.name: App.tr(row.verified ? "members-verified" : "members-unverified", App.revision)
            }
            ColumnLayout {
                spacing: 0
                Layout.fillWidth: true
                Txt {
                    text: row.modelData.name
                    font.bold: true
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                Txt {
                    visible: !!row.modelData.detail && row.modelData.detail !== row.modelData.name
                    text: row.modelData.detail || ""
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                Txt {
                    text: App.tr(row.plain ? "members-not-applicable" : row.verified ? "members-verified" : "members-unverified", App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
            }
            AppButton {
                visible: !row.plain && !row.verified
                text: App.tr("members-verify", App.revision)
                Accessible.name: App.trArgs("members-verify-named", JSON.stringify({ name: row.modelData.name }), App.revision)
                onClicked: root.verifyRequested(root.accountId, row.modelData.id)
            }
        }
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        Item { Layout.fillWidth: true }
        AppButton {
            text: App.tr("members-close", App.revision)
            onClicked: root.close()
        }
    }
}
