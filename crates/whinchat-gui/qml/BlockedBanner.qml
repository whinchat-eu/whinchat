import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// One card per blocked account of the selected area: why it is blocked and the way to
// allow the connection on purpose (after a strong warning). Blocked accounts
// contribute no conversations, so this is where the person learns about them.
Column {
    id: root
    signal detailsRequested(string accountId)

    spacing: Theme.s2

    AllowUnprotectedDialog {
        id: allow
    }
    Repeater {
        model: AccountsModel
        delegate: Rectangle {
            id: card
            required property var model
            readonly property bool shown: model.state === "blocked"
                && (App.currentArea === "" || model.areaId === App.currentArea)
            visible: shown
            width: root.width
            height: shown ? content.implicitHeight + 2 * Theme.s3 : 0
            radius: Theme.radiusM
            color: Theme.dangerBg
            Accessible.role: Accessible.AlertMessage
            Accessible.name: App.trArgs("blocked-title", JSON.stringify({ account: model.label }), App.revision)
                + ". " + model.errorText

            ColumnLayout {
                id: content
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s2
                RowLayout {
                    spacing: Theme.s2
                    Layout.fillWidth: true
                    Icon {
                        name: "warning-circle"
                        color: Theme.danger
                    }
                    AccountDot {
                        accountColor: card.model.color
                        abbr: card.model.abbr
                        label: card.model.label
                        size: Theme.px(12)
                    }
                    Txt {
                        text: App.trArgs("blocked-title", JSON.stringify({ account: card.model.label }), App.revision)
                        color: Theme.danger
                        font.bold: true
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                }
                Txt {
                    text: card.model.errorText !== "" ? card.model.errorText : App.tr("blocked-text", App.revision)
                    color: Theme.danger
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                Flow {
                    spacing: Theme.s2
                    Layout.fillWidth: true
                    AppButton {
                        text: App.tr("unprotected-allow-anyway", App.revision)
                        onClicked: allow.ask(card.model.accountId, card.model.label)
                    }
                    AppButton {
                        kind: "ghost"
                        text: App.tr("blocked-details", App.revision)
                        onClicked: root.detailsRequested(card.model.accountId)
                    }
                }
            }
        }
    }
}
