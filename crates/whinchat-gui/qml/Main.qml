import QtQuick
import QtQuick.Controls
import eu.whinchat.app

ApplicationWindow {
    visible: true
    width: 960
    height: 640
    title: "Whinchat"
    Component.onCompleted: App.init()
    Label {
        anchors.centerIn: parent
        text: App.tr("app-name", App.revision)
    }
}
