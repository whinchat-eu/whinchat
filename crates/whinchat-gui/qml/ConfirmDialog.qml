import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Asks before a risky step. With `requireWord` the person has to type that word
// before the confirm button works; `danger` makes the confirm button red.
AppDialog {
    id: root
    property string message
    property string confirmText
    property bool danger: false
    property string requireWord: ""
    readonly property bool wordOk: requireWord === "" || word.text.trim().toLowerCase() === requireWord.toLowerCase()
    signal confirmed

    onAboutToShow: word.clear()
    onOpened: if (requireWord !== "") word.forceActiveFocus()

    Txt {
        text: root.message
        Layout.fillWidth: true
    }
    Txt {
        visible: root.requireWord !== ""
        text: App.trArgs("dialog-type-word", JSON.stringify({ word: root.requireWord }), App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    InputField {
        id: word
        visible: root.requireWord !== ""
        Accessible.name: App.trArgs("dialog-type-word", JSON.stringify({ word: root.requireWord }), App.revision)
        Layout.fillWidth: true
        onAccepted: if (root.wordOk) confirm.clicked()
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        spacing: Theme.s2
        Item { Layout.fillWidth: true }
        AppButton {
            text: App.tr("dialog-cancel", App.revision)
            onClicked: root.close()
        }
        AppButton {
            id: confirm
            kind: root.danger ? "danger" : "primary"
            text: root.confirmText
            enabled: root.wordOk
            onClicked: {
                root.close()
                root.confirmed()
            }
        }
    }
}
