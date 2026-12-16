import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// First step: pick the kind of account (signing in inside the app, or with a device code).
ColumnLayout {
    id: root
    signal picked(string kind, bool browser)

    spacing: Theme.s3

    component KindCard: Button {
        id: card
        property string kind
        property string glyph
        property string title
        property string hint

        Layout.fillWidth: true
        implicitHeight: 76
        hoverEnabled: true
        focusPolicy: Qt.StrongFocus
        Accessible.name: title + ". " + hint
        background: Rectangle {
            radius: Theme.radiusL
            color: card.down ? Theme.press : card.hovered ? Theme.hover : Theme.card
            border.width: card.visualFocus ? 3 : 1
            border.color: card.visualFocus ? Theme.focus : Theme.outline
        }
        contentItem: RowLayout {
            spacing: Theme.s4
            Avatar {
                glyph: card.glyph
                name: card.kind
                size: 44
                Layout.leftMargin: Theme.s2
            }
            ColumnLayout {
                spacing: 2
                Layout.fillWidth: true
                Txt {
                    text: card.title
                    font.bold: true
                    font.pixelSize: Theme.fontLarge
                    Layout.fillWidth: true
                }
                Txt {
                    text: card.hint
                    color: Theme.muted
                    Layout.fillWidth: true
                }
            }
            Icon {
                name: "caret-left"
                rotation: 180
                color: Theme.muted
                Layout.rightMargin: Theme.s2
            }
        }
    }

    KindCard {
        kind: "personal"
        onClicked: root.picked(kind, !deviceBox.checked)
        glyph: "house"
        title: App.tr("sign-in-kind-personal", App.revision)
        hint: App.tr("sign-in-kind-personal-hint", App.revision)
    }
    KindCard {
        kind: "work"
        onClicked: root.picked(kind, !deviceBox.checked)
        glyph: "briefcase"
        title: App.tr("sign-in-kind-work", App.revision)
        hint: App.tr("sign-in-kind-work-hint", App.revision)
    }
    CheckBox {
        id: deviceBox
        text: App.tr("sign-in-use-device-code", App.revision)
        Layout.topMargin: Theme.s2
        indicator: Rectangle {
            x: 0
            y: (parent.height - height) / 2
            width: 22
            height: 22
            radius: 5
            color: Theme.card
            border.width: deviceBox.visualFocus ? 3 : 2
            border.color: deviceBox.visualFocus ? Theme.focus : Theme.text
            Icon {
                visible: deviceBox.checked
                anchors.centerIn: parent
                name: "check"
                size: 16
            }
        }
        contentItem: Txt {
            text: deviceBox.text
            leftPadding: 22 + Theme.s2
            verticalAlignment: Text.AlignVCenter
        }
    }
}
