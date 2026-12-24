import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Focus profiles: named sets of choices (a presence status on the accounts, what is muted, what
// still notifies, an end time, a weekly start) that are started by hand, from the tray or by a
// schedule the person wrote. Ending one puts the presences back. Nothing leaves this device
// except the presence the person chose to publish, and only on accounts whose own privacy setting
// allows it.
SettingsPage {
    id: root
    title: App.tr("settings-page-focus", App.revision)
    readonly property var profiles: Util.parse(Focus.profilesJson)
    readonly property var active: Util.parseObject(Focus.activeJson)
    readonly property alias cards: cardRepeater

    Txt {
        text: App.tr("focus-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Rectangle {
        visible: root.active !== null
        Layout.fillWidth: true
        implicitHeight: banner.implicitHeight + 2 * Theme.s3
        radius: Theme.radiusM
        color: Theme.card
        border.color: Theme.accent
        RowLayout {
            id: banner
            anchors.fill: parent
            anchors.margins: Theme.s3
            Txt {
                // A status for several accounts has no name of its own (SharedStatusDialog).
                readonly property string name: root.active && root.active.shared ? App.tr("shared-status-title", App.revision)
                    : root.active ? root.active.name : ""
                text: !root.active ? ""
                    : root.active.ending ? App.trArgs("focus-ending", JSON.stringify({ name: name }), App.revision)
                    : root.active.shared ? App.trArgs("shared-status-active-until", JSON.stringify({ presence: App.tr("presence-" + root.active.presence, App.revision), time: Util.clockTime(root.active.endMs) }), App.revision)
                    : App.trArgs("focus-active", JSON.stringify({ name: name }), App.revision)
                font.bold: true
                Layout.fillWidth: true
            }
            AppButton {
                visible: root.active !== null && !root.active.ending
                text: App.tr(root.active && root.active.shared ? "shared-status-end" : "focus-end", App.revision)
                onClicked: Focus.end()
            }
        }
    }
    Repeater {
        id: cardRepeater
        model: root.profiles
        delegate: FocusProfileCard {
            required property var modelData
            Layout.fillWidth: true
            profile: modelData
        }
    }
    Txt {
        visible: root.profiles.length === 0
        text: App.tr("focus-none", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    AppButton {
        glyph: "plus"
        text: App.tr("focus-new", App.revision)
        onClicked: Focus.saveProfile(JSON.stringify({ id: "", name: App.tr("focus-new-name", App.revision),
            presence: "dnd", accounts: [], muteAccounts: [], muteAreas: [], muteConversations: [],
            policy: "alarm", autoEndMinutes: 0, schedule: [] }))
    }
    Txt {
        text: App.tr("focus-shortcut", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
}
