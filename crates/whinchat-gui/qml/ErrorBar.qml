import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Last error with a close button; visible only while App.errorText is set.
Rectangle {
    visible: App.errorText !== ""
    color: Theme.dangerBg
    implicitHeight: row.implicitHeight + 2 * Theme.s2
    Accessible.role: Accessible.AlertMessage
    Accessible.name: App.errorText

    RowLayout {
        id: row
        anchors.fill: parent
        anchors.leftMargin: Theme.s3
        anchors.rightMargin: Theme.s1
        anchors.topMargin: Theme.s2
        anchors.bottomMargin: Theme.s2
        spacing: Theme.s3
        Icon {
            name: "warning-circle"
            color: Theme.danger
            Layout.alignment: Qt.AlignTop
            Layout.topMargin: Theme.s2
        }
        Txt {
            text: App.errorText
            color: Theme.danger
            Layout.fillWidth: true
            Layout.alignment: Qt.AlignVCenter
        }
        IconButton {
            glyph: "x"
            tip: App.tr("dismiss", App.revision)
            iconColor: Theme.danger
            Layout.alignment: Qt.AlignTop
            onClicked: App.clearError()
        }
    }
}
