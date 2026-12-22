import QtQuick
import QtQuick.Layouts
import eu.whinchat.app
import "PanicKeys.js" as PanicKeys

// The stored panic shortcut is one the app or the text field uses (it can come from a settings
// file written by hand or by an older version). It is never switched off or changed silently:
// this line says so at every start, with a way to the setting. Dismissing hides it for this run only.
Rectangle {
    id: root
    signal changeRequested
    property bool dismissed: false
    readonly property bool conflict: PanicKeys.isReserved(Privacy.panicShortcut)

    objectName: "panicShortcutNotice"
    visible: conflict && !dismissed
    color: Theme.warnBg
    implicitHeight: row.implicitHeight + 2 * Theme.s2
    Accessible.role: Accessible.AlertMessage
    Accessible.name: text.text

    RowLayout {
        id: row
        anchors.fill: parent
        anchors.leftMargin: Theme.s3
        anchors.rightMargin: Theme.s1
        anchors.topMargin: Theme.s2
        anchors.bottomMargin: Theme.s2
        spacing: Theme.s3
        Txt {
            id: text
            text: App.trArgs("lock-shortcut-conflict", JSON.stringify({ keys: Privacy.panicShortcut }), App.revision)
            font.bold: true
            Layout.fillWidth: true
            Layout.alignment: Qt.AlignVCenter
        }
        AppButton {
            kind: "ghost"
            text: App.tr("lock-shortcut-conflict-change", App.revision)
            onClicked: root.changeRequested()
        }
        IconButton {
            glyph: "x"
            tip: App.tr("dismiss", App.revision)
            onClicked: root.dismissed = true
        }
    }
}
