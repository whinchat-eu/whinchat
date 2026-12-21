import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// "Version X is available": a notice with a link to the release page and a
// dismiss button. It never downloads or installs anything.
Rectangle {
    visible: App.updateVersion !== ""
    color: Theme.warnBg
    implicitHeight: row.implicitHeight + 2 * Theme.s2
    Accessible.role: Accessible.AlertMessage
    Accessible.name: App.trArgs("update-available", JSON.stringify({ version: App.updateVersion }), App.revision)

    RowLayout {
        id: row
        anchors.fill: parent
        anchors.leftMargin: Theme.s3
        anchors.rightMargin: Theme.s1
        anchors.topMargin: Theme.s2
        anchors.bottomMargin: Theme.s2
        spacing: Theme.s3
        Txt {
            text: App.trArgs("update-available", JSON.stringify({ version: App.updateVersion }), App.revision)
            font.bold: true
            Layout.fillWidth: true
            Layout.alignment: Qt.AlignVCenter
        }
        AppButton {
            kind: "ghost"
            glyph: "arrow-square-out"
            text: App.tr("update-open", App.revision)
            onClicked: Qt.openUrlExternally(App.updateUrl)
        }
        IconButton {
            glyph: "x"
            tip: App.tr("dismiss", App.revision)
            onClicked: App.dismissUpdate()
        }
    }
}
