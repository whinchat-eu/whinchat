import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The main window's reminder that the screen is shared (or that the system's dialog waits for a
// choice) in a call: it stays as long as the share lives, cannot be closed, and has the stop
// button. The call window carries the same banner; this one is for when that window is behind
// others or small.
Rectangle {
    id: root
    objectName: "sharingStrip"

    // The first call that shares or asks: { account, call, live }.
    readonly property var share: {
        const rows = Util.parse(Calls.callsJson) || []
        for (let i = 0; i < rows.length; i++) {
            if (rows[i].sharing === true || rows[i].sharingAsking === true)
                return { account: rows[i].account, call: rows[i].call, live: rows[i].sharing === true }
        }
        return null
    }

    visible: share !== null && !Privacy.locked
    implicitHeight: visible ? line.implicitHeight + 2 * Theme.s2 : 0
    color: Theme.warnBg
    Accessible.role: Accessible.AlertMessage
    Accessible.name: share && share.live ? App.tr("call-sharing-banner", App.revision) : App.tr("call-sharing-asking", App.revision)

    RowLayout {
        id: line
        anchors.fill: parent
        anchors.leftMargin: Theme.s3
        anchors.rightMargin: Theme.s2
        anchors.topMargin: Theme.s1
        anchors.bottomMargin: Theme.s1
        spacing: Theme.s2
        Icon {
            name: "monitor-arrow-up"
            color: Theme.warn
        }
        Txt {
            objectName: "sharingStripText"
            text: root.share && root.share.live ? App.tr("call-sharing-banner", App.revision) : App.tr("call-sharing-asking", App.revision)
            font.bold: true
            color: Theme.warn
            wrapMode: Text.WordWrap
            Layout.fillWidth: true
        }
        AppButton {
            objectName: "sharingStripStop"
            text: root.share && root.share.live ? App.tr("call-sharing-stop", App.revision) : App.tr("call-sharing-cancel", App.revision)
            onClicked: Calls.setScreenShare(root.share.account, root.share.call, false)
        }
    }
}
