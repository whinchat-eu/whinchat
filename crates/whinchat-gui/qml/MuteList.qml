import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The conversations muted on this computer ("Mute..." in the conversation menu), with the time
// the mute ends, a button to lift each one and one to clear them all. Nothing shows when there
// are none.
ColumnLayout {
    id: root
    objectName: "muteList"
    spacing: Theme.s2

    readonly property var mutes: Util.parse(Comfort.mutesJson) || []
    visible: mutes.length > 0

    function until(m) {
        if (!m.untilMs)
            return App.tr("mute-until-off", App.revision)
        return App.trArgs("mute-until", JSON.stringify({ time: Util.dateTime(m.untilMs) }), App.revision)
    }

    Txt {
        text: App.tr("mute-list-title", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("mute-list-hint", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Repeater {
        model: root.mutes
        delegate: Rectangle {
            id: row
            required property var modelData
            objectName: "mute-row"
            Layout.fillWidth: true
            implicitHeight: line.implicitHeight + 2 * Theme.s2
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
            RowLayout {
                id: line
                anchors.fill: parent
                anchors.margins: Theme.s2
                spacing: Theme.s2
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    Txt {
                        text: row.modelData.title + (row.modelData.accountName !== "" ? " · " + row.modelData.accountName : "")
                        font.bold: true
                        elide: Text.ElideRight
                        Layout.fillWidth: true
                    }
                    Txt {
                        text: root.until(row.modelData) + (row.modelData.service ? "" : " · " + App.tr("mute-this-computer", App.revision))
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                }
                AppButton {
                    objectName: "mute-lift"
                    text: App.tr("mute-lift", App.revision)
                    Accessible.name: App.trArgs("mute-lift-named", JSON.stringify({ title: row.modelData.title }), App.revision)
                    onClicked: Comfort.muteChat(row.modelData.account, row.modelData.conversation, "off")
                }
            }
        }
    }
    AppButton {
        objectName: "mute-clear"
        text: App.tr("mute-clear", App.revision)
        onClicked: Comfort.clearMutes()
    }
}
