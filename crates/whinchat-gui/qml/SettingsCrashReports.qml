import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Dialogs
import QtQuick.Layouts
import eu.whinchat.app

// Crash reports (opt-in). Off by default; then nothing is written. When on, a crash or a panic
// leaves a small local report. Nothing is sent by itself: "Review" shows every field with its
// real value and the exact text, and only "Send" in that dialog posts those bytes, once, to the
// address the person configured (empty by default; there is no built-in server).
// `CrashReports.*Json` are described in docs/gui-contract.md.
Item {
    id: root
    readonly property var settings: Util.parseObject(CrashReports.settingsJson) || ({})
    readonly property var reports: Util.parse(CrashReports.reportsJson) || []
    readonly property var review: Util.parseObject(CrashReports.reviewJson) || ({ open: false })
    readonly property bool allowed: settings.allowed !== false
    readonly property alias reviewDialog: dialog
    property string urlError: ""
    property string saveState: ""

    function closePopups() {
        dialog.close()
        wipe.close()
    }
    function localPath(url) {
        return decodeURIComponent(url.toString().replace(/^file:\/\//, ""))
    }
    function whenText(ms) {
        return ms > 0 ? Qt.formatDateTime(new Date(ms), "yyyy-MM-dd HH:mm") : ""
    }
    function reportName(r) {
        return App.trArgs("crash-report-row", JSON.stringify({ when: root.whenText(r.timeMs), component: r.component }), App.revision)
    }
    function fieldText(f) {
        return f.value === "" ? "—" : f.value
    }

    Connections {
        target: CrashReports
        // A review that was closed from outside (a policy, a delete) closes the dialog too.
        function onReviewJsonChanged() {
            if (root.review.open !== true && dialog.opened)
                dialog.close()
        }
    }

    ConfirmDialog {
        id: wipe
        objectName: "wipeDialog"
        title: App.tr("crash-delete-all-title", App.revision)
        message: App.tr("crash-delete-all-text", App.revision)
        confirmText: App.tr("crash-delete-all", App.revision)
        danger: true
        onConfirmed: CrashReports.deleteAll()
    }

    Component {
        id: saveDialog
        FileDialog {
            fileMode: FileDialog.SaveFile
            title: App.tr("crash-save-choose", App.revision)
            nameFilters: [App.tr("crash-save-filter", App.revision)]
            defaultSuffix: "json"
            onAccepted: {
                root.saveState = CrashReports.saveReview(root.localPath(selectedFile)) ? "ok" : "failed"
                destroy()
            }
            onRejected: destroy()
        }
    }

    // The review: what would be sent, field by field, and the exact text.
    AppDialog {
        id: dialog
        objectName: "reviewDialog"
        title: App.tr("crash-review-title", App.revision)
        preferredWidth: Theme.px(680)
        onClosed: {
            CrashReports.closeReview()
            root.saveState = ""
        }
        Txt {
            text: App.tr("crash-review-intro", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Repeater {
            model: root.review.open === true ? root.review.fields : []
            delegate: ColumnLayout {
                id: fieldRow
                required property var modelData
                objectName: "reviewField"
                Layout.fillWidth: true
                spacing: 2
                CheckBox {
                    id: box
                    objectName: "reviewFieldBox-" + fieldRow.modelData.key
                    text: App.tr("crash-field-" + fieldRow.modelData.key.replace(/_/g, "-"), App.revision)
                    checked: fieldRow.modelData.included
                    enabled: fieldRow.modelData.optional
                    font.bold: true
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontBody
                    palette.windowText: Theme.text
                    Accessible.description: fieldRow.modelData.optional
                        ? App.tr("crash-field-optional", App.revision)
                        : App.tr("crash-field-fixed", App.revision)
                    onToggled: {
                        const want = checked
                        checked = Qt.binding(() => fieldRow.modelData.included)
                        CrashReports.setField(fieldRow.modelData.key, want)
                    }
                }
                Txt {
                    objectName: "reviewFieldValue"
                    visible: fieldRow.modelData.included
                    text: root.fieldText(fieldRow.modelData)
                    color: Theme.muted
                    font.family: "monospace"
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                    Layout.leftMargin: Theme.s5
                    textFormat: Text.PlainText
                }
            }
        }
        Txt {
            text: App.tr("crash-review-exact", App.revision)
            font.bold: true
            Layout.fillWidth: true
            Layout.topMargin: Theme.s2
        }
        // The exact bytes. Read-only, selectable, copyable.
        ScrollView {
            Layout.fillWidth: true
            Layout.preferredHeight: Theme.px(160)
            clip: true
            ScrollBar.vertical: AppScrollBar {}
            TextArea {
                objectName: "reviewText"
                readOnly: true
                text: root.review.open === true ? root.review.text : ""
                wrapMode: TextEdit.WrapAnywhere
                selectByMouse: true
                font.family: "monospace"
                font.pixelSize: Theme.fontSmall
                color: Theme.text
                background: Rectangle {
                    radius: Theme.radiusM
                    color: Theme.card
                    border.color: Theme.outline
                }
                Accessible.name: App.tr("crash-review-exact", App.revision)
            }
        }
        Txt {
            objectName: "reviewTarget"
            text: root.review.uploadHost
                ? App.trArgs("crash-send-target", JSON.stringify({ host: root.review.uploadHost }), App.revision)
                : App.tr("crash-send-no-target", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Txt {
            objectName: "reviewStatus"
            readonly property string phase: root.review.phase || "idle"
            visible: phase !== "idle" || root.saveState !== ""
            text: phase === "sending" ? App.tr("crash-send-sending", App.revision)
                : phase === "sent" ? App.tr("crash-send-sent", App.revision)
                : phase === "failed" ? App.tr("crash-send-error-" + (root.review.error || "network"), App.revision)
                : root.saveState === "ok" ? App.tr("crash-save-ok", App.revision)
                : App.tr("crash-save-failed", App.revision)
            color: phase === "failed" || (phase === "idle" && root.saveState === "failed") ? Theme.danger : Theme.text
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        Flow {
            Layout.fillWidth: true
            spacing: Theme.s2
            CopyButton {
                objectName: "reviewCopy"
                label: App.tr("crash-copy", App.revision)
                value: CrashReports.reviewText()
                // The text is read when the button is pressed, not when the dialog opens.
                onClicked: value = CrashReports.reviewText()
            }
            AppButton {
                objectName: "reviewSave"
                text: App.tr("crash-save", App.revision)
                onClicked: saveDialog.createObject(root).open()
            }
            AppButton {
                objectName: "reviewDelete"
                text: App.tr("crash-delete", App.revision)
                onClicked: {
                    CrashReports.deleteReport(root.review.id)
                    dialog.close()
                }
            }
            AppButton {
                objectName: "reviewSend"
                kind: "primary"
                text: App.tr("crash-send", App.revision)
                enabled: root.review.canSend === true
                onClicked: CrashReports.send()
            }
        }
    }

    SettingsPage {
        anchors.fill: parent
        title: App.tr("settings-page-crash", App.revision)

        Txt {
            text: App.tr("crash-intro", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Txt {
            objectName: "policyNote"
            visible: !root.allowed
            text: App.tr("crash-policy-blocked", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        SwitchRow {
            objectName: "keepLocal"
            Layout.fillWidth: true
            enabled: root.allowed
            label: App.tr("crash-keep-local", App.revision)
            hint: App.tr("crash-keep-local-hint", App.revision)
            value: root.settings.keepLocal === true && root.allowed
            onToggledTo: on => CrashReports.setKeepLocal(on)
        }
        SwitchRow {
            objectName: "includeHosts"
            Layout.fillWidth: true
            enabled: root.allowed
            label: App.tr("crash-include-hosts", App.revision)
            hint: App.tr("crash-include-hosts-hint", App.revision)
            value: root.settings.includeHosts === true
            onToggledTo: on => CrashReports.setIncludeHosts(on)
        }
        ChoiceRow {
            Layout.fillWidth: true
            title: App.tr("crash-retention", App.revision)
            current: String(root.settings.retentionDays || 14)
            choices: [7, 14, 30, 90].map(d => ({ value: String(d), label: App.trArgs("crash-retention-days", JSON.stringify({ n: d }), App.revision) }))
            onPicked: v => CrashReports.setRetentionDays(parseInt(v))
        }
        Txt {
            text: App.tr("crash-upload-title", App.revision)
            font.bold: true
            Layout.fillWidth: true
        }
        Txt {
            text: App.tr("crash-upload-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        InputField {
            id: urlField
            objectName: "uploadUrl"
            Layout.fillWidth: true
            enabled: root.allowed
            placeholderText: App.tr("crash-upload-placeholder", App.revision)
            invalid: root.urlError !== ""
            Accessible.name: App.tr("crash-upload-title", App.revision)
            Binding on text {
                value: root.settings.uploadUrl || ""
                when: !urlField.activeFocus
            }
            onEditingFinished: root.urlError = CrashReports.setUploadUrl(text)
            onTextEdited: root.urlError = ""
        }
        Txt {
            objectName: "uploadError"
            visible: root.urlError !== ""
            text: App.tr("crash-url-error-" + root.urlError, App.revision)
            color: Theme.danger
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        Txt {
            visible: root.settings.uploadUrl === ""
            text: App.tr("crash-upload-none", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Rectangle { Layout.fillWidth: true; Layout.preferredHeight: 1; color: Theme.line }
        Txt {
            text: App.tr("crash-list-title", App.revision)
            font.bold: true
            Layout.fillWidth: true
        }
        Txt {
            objectName: "listEmpty"
            visible: root.reports.length === 0
            text: App.tr("crash-list-empty", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Repeater {
            model: root.reports
            delegate: RowLayout {
                id: row
                required property var modelData
                objectName: "reportRow"
                Layout.fillWidth: true
                spacing: Theme.s2
                Txt {
                    text: root.reportName(row.modelData)
                    elide: Text.ElideRight
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                AppButton {
                    objectName: "reportReview"
                    text: App.tr("crash-review", App.revision)
                    Accessible.name: App.trArgs("crash-review-named", JSON.stringify({ name: root.reportName(row.modelData) }), App.revision)
                    onClicked: {
                        if (CrashReports.openReview(row.modelData.id))
                            dialog.open()
                    }
                }
                AppButton {
                    objectName: "reportDelete"
                    text: App.tr("crash-delete", App.revision)
                    Accessible.name: App.trArgs("crash-delete-named", JSON.stringify({ name: root.reportName(row.modelData) }), App.revision)
                    onClicked: CrashReports.deleteReport(row.modelData.id)
                }
            }
        }
        AppButton {
            objectName: "deleteAll"
            visible: root.reports.length > 0
            text: App.tr("crash-delete-all", App.revision)
            onClicked: wipe.open()
        }
    }
}
