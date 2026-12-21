import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// What is loaded and sent: external content, notifications, receipts and typing per
// account, the data sheet of each account, and the way to wipe every local file.
Item {
    id: root
    property bool sheet: false

    function showSheet(id) {
        if (id === "") {
            sheet = false
            return
        }
        if (id === "app") {   // the data sheet of the update check
            sheet = true
            sheetView.show("app", App.tr("sheet-app-name", App.revision))
            return
        }
        for (let i = 0; i < AccountsModel.rowCount(); i++) {
            if (AccountsModel.idAt(i) === id) {
                sheet = true
                sheetView.show(id, labelOf(id))
                return
            }
        }
    }
    // The label of an account: the row is found through a hidden repeater.
    function labelOf(id) {
        for (let i = 0; i < labels.count; i++)
            if (labels.itemAt(i).accountId === id)
                return labels.itemAt(i).label
        return ""
    }
    function closePopups() {
        wipe.close()
    }

    Repeater {
        id: labels
        model: AccountsModel
        delegate: Item {
            visible: false
            required property string accountId
            required property string label
        }
    }
    ConfirmDialog {
        id: wipe
        title: App.tr("privacy-delete-title", App.revision)
        message: App.tr("privacy-delete-text", App.revision)
        confirmText: App.tr("privacy-delete-confirm", App.revision)
        requireWord: App.tr("privacy-delete-word", App.revision)
        danger: true
        onConfirmed: App.deleteAllLocalData()
    }

    DataSheetView {
        id: sheetView
        anchors.fill: parent
        visible: root.sheet
        onBack: root.sheet = false
    }
    SettingsPage {
        anchors.fill: parent
        visible: !root.sheet
        title: App.tr("settings-page-privacy", App.revision)

        SwitchRow {
            Layout.fillWidth: true
            label: App.tr("privacy-external-on-click", App.revision)
            hint: App.tr("privacy-external-on-click-hint", App.revision)
            value: App.loadExternalOnClick
            enabled: Util.policyLock(App.policyJson, "load_external_on_click") === null
            onToggledTo: on => App.setLoadExternalOnClick(on)
        }
        PolicyNote { lockKey: "load_external_on_click" }
        SwitchRow {
            Layout.fillWidth: true
            label: App.tr("privacy-link-previews", App.revision)
            hint: App.tr("privacy-link-previews-hint", App.revision)
            value: LinkPreviews.enabled
            onToggledTo: on => LinkPreviews.setEnabled(on)
        }
        SwitchRow {
            Layout.fillWidth: true
            label: App.tr("privacy-hide-notification-text", App.revision)
            hint: App.tr("privacy-hide-notification-text-hint", App.revision)
            value: App.notificationHideContent
            enabled: Util.policyLock(App.policyJson, "notification_hide_content") === null
            onToggledTo: on => App.setNotificationHideContent(on)
        }
        PolicyNote { lockKey: "notification_hide_content" }
        UpdateSettings {
            Layout.fillWidth: true
            onDataSheetRequested: root.showSheet("app")
        }
        Txt {
            text: App.tr("privacy-accounts", App.revision)
            font.bold: true
            font.pixelSize: Theme.fontLarge
            Layout.fillWidth: true
            Layout.topMargin: Theme.s2
            Accessible.role: Accessible.Heading
        }
        Repeater {
            model: AccountsModel
            delegate: Rectangle {
                id: card
                required property var model
                Layout.fillWidth: true
                implicitHeight: col.implicitHeight + 2 * Theme.s3
                radius: Theme.radiusM
                color: Theme.card
                border.color: Theme.line
                ColumnLayout {
                    id: col
                    anchors.fill: parent
                    anchors.margins: Theme.s3
                    spacing: Theme.s2
                    RowLayout {
                        spacing: Theme.s2
                        Layout.fillWidth: true
                        AccountDot {
                            accountColor: card.model.color
                            abbr: card.model.abbr
                            label: card.model.label
                            size: Theme.px(24)
                            showAbbr: true
                        }
                        Txt {
                            text: card.model.label
                            font.bold: true
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                        }
                        AppButton {
                            text: App.tr("account-data-sheet", App.revision)
                            Accessible.name: App.trArgs("sheet-title", JSON.stringify({ account: card.model.label }), App.revision)
                            onClicked: root.showSheet(card.model.accountId)
                        }
                    }
                    SwitchRow {
                        visible: card.model.capReadReceipts
                        Layout.fillWidth: true
                        label: App.tr("privacy-read-receipts", App.revision)
                        hint: App.tr("privacy-read-receipts-hint", App.revision)
                        value: card.model.readReceipts
                        onToggledTo: on => App.setReadReceipts(card.model.accountId, on)
                    }
                    SwitchRow {
                        visible: card.model.capTypingIndicator
                        Layout.fillWidth: true
                        label: App.tr("privacy-typing", App.revision)
                        hint: App.tr("privacy-typing-hint", App.revision)
                        value: card.model.typingIndicator
                        onToggledTo: on => App.setTypingIndicator(card.model.accountId, on)
                    }
                }
            }
        }
        TrackerSettings {
            Layout.fillWidth: true
        }
        Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.line }
        Txt {
            text: App.tr("privacy-delete-intro", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        AppButton {
            text: App.tr("privacy-delete-all", App.revision)
            onClicked: wipe.open()
        }
    }
}
