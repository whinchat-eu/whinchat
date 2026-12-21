import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "AiLang.js" as AiLang

// Translation (EXPERIMENTAL): the switch (off until the person turns it on), the state of the
// engine (a program installed beside the application, see docs/ai.md), the models the person
// downloads one by one after seeing the host, the size and the checksums, and the language the
// translations are made into. Nothing is downloaded without the click on the confirmed dialog.
// `Ai.stateJson` is described in docs/gui-contract.md.
Item {
    id: root
    objectName: "translationPage"
    readonly property var view: Util.parseObject(Ai.stateJson) || ({})
    readonly property var tr: view.translation || ({})
    readonly property var models: tr.models || []
    readonly property bool allowed: Ai.allowed
    readonly property bool on: tr.enabled === true
    readonly property alias downloadDialog: download
    property var pending: null

    function closePopups() {
        download.close()
        remove.close()
    }
    function lang(code) {
        return AiLang.name(App.tr, App.revision, code)
    }
    onVisibleChanged: if (visible) Ai.refresh()

    // The person sees what is fetched, from where and how it is checked, before it starts.
    AppDialog {
        id: download
        objectName: "downloadDialog"
        title: App.tr("ai-download-title", App.revision)
        Txt {
            objectName: "downloadText"
            text: root.pending ? App.trArgs("ai-download-text", JSON.stringify({
                from: root.lang(root.pending.from), to: root.lang(root.pending.to),
                host: root.pending.host, size: Util.bytesText(root.pending.size) }), App.revision) : ""
            Layout.fillWidth: true
        }
        Repeater {
            model: root.pending ? root.pending.files : []
            delegate: Txt {
                required property var modelData
                objectName: "downloadFile"
                text: App.trArgs("ai-download-file", JSON.stringify({ name: modelData.name,
                    size: Util.bytesText(modelData.size), sha: modelData.sha256 }), App.revision)
                font.pixelSize: Theme.fontSmall
                wrapMode: Text.WrapAnywhere
                Layout.fillWidth: true
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            AppButton {
                text: App.tr("dialog-cancel", App.revision)
                onClicked: download.close()
            }
            AppButton {
                objectName: "downloadConfirm"
                kind: "primary"
                text: App.tr("ai-model-download", App.revision)
                onClicked: {
                    download.close()
                    if (root.pending)
                        Ai.downloadModel(root.pending.id)
                }
            }
        }
    }

    ConfirmDialog {
        id: remove
        title: App.tr("ai-delete-title", App.revision)
        message: App.tr("ai-delete-text", App.revision)
        confirmText: App.tr("ai-model-delete", App.revision)
        danger: true
        onConfirmed: if (root.pending) Ai.deleteModel(root.pending.id)
    }

    SettingsPage {
        anchors.fill: parent
        title: App.tr("settings-page-translation", App.revision)

        Txt {
            text: App.tr("ai-experimental", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
        }
        Txt {
            text: App.tr("ai-translation-intro", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Txt {
            objectName: "forbidden"
            visible: !root.allowed
            text: App.tr("ai-forbidden", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        SwitchRow {
            objectName: "translationSwitch"
            enabled: root.allowed
            label: App.tr("ai-translation-switch", App.revision)
            hint: App.tr("ai-translation-switch-hint", App.revision)
            value: root.on
            Layout.fillWidth: true
            onToggledTo: on => Ai.setTranslationEnabled(on)
        }
        Txt {
            objectName: "engineState"
            visible: root.on
            readonly property string engine: root.tr.engine || ""
            text: App.tr("ai-engine-" + engine, App.revision)
            color: engine === "ready" ? Theme.muted : Theme.warn
            font.bold: engine !== "ready"
            Layout.fillWidth: true
            Accessible.role: Accessible.StaticText
        }
        Txt {
            visible: root.on && (root.tr.engine || "") !== "ready"
            text: App.tr("ai-engine-help", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        ChoiceRow {
            visible: root.on
            Layout.fillWidth: true
            title: App.tr("ai-target-title", App.revision)
            current: root.tr.target || ""
            choices: [{ value: "", label: App.tr("ai-target-default", App.revision) }]
                .concat((root.view.languages || []).map(c => ({ value: c, label: root.lang(c) })))
            onPicked: v => Ai.setTarget(v)
        }
        Txt {
            visible: root.on
            text: App.tr("ai-models-title", App.revision)
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.Heading
        }
        Txt {
            objectName: "noModels"
            visible: root.on && root.models.length === 0
            text: App.tr("ai-models-empty", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Repeater {
            model: root.on ? root.models : []
            delegate: Rectangle {
                id: card
                required property var modelData
                readonly property bool busy: modelData.progress !== null && modelData.progress !== undefined
                objectName: "model-" + modelData.id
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
                    Txt {
                        text: App.trArgs("ai-model-line", JSON.stringify({ from: root.lang(card.modelData.from),
                            to: root.lang(card.modelData.to), version: card.modelData.version,
                            size: Util.bytesText(card.modelData.size) }), App.revision)
                        font.bold: true
                        Layout.fillWidth: true
                    }
                    Txt {
                        text: App.trArgs("ai-model-source", JSON.stringify({ host: card.modelData.host,
                            licence: card.modelData.licence }), App.revision)
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                    Txt {
                        objectName: "modelState"
                        text: card.busy
                            ? App.trArgs("ai-model-progress", JSON.stringify({ percent: card.modelData.progress.total > 0
                                ? Math.floor(100 * card.modelData.progress.done / card.modelData.progress.total) : 0 }), App.revision)
                            : card.modelData.installed
                            ? App.trArgs("ai-model-installed", JSON.stringify({ size: Util.bytesText(card.modelData.bytes) }), App.revision)
                            : card.modelData.error !== "" ? App.tr("ai-model-error-" + card.modelData.error, App.revision) : ""
                        visible: text !== ""
                        color: card.modelData.error !== "" && !card.busy ? Theme.warn : Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                    RowLayout {
                        spacing: Theme.s2
                        AppButton {
                            objectName: "downloadButton"
                            visible: !card.modelData.installed && !card.busy
                            text: App.tr("ai-model-download", App.revision)
                            enabled: root.allowed && (view.installable === true)
                            onClicked: {
                                root.pending = card.modelData
                                download.open()
                            }
                        }
                        AppButton {
                            visible: card.busy
                            text: App.tr("ai-model-cancel", App.revision)
                            onClicked: Ai.cancelDownload(card.modelData.id)
                        }
                        AppButton {
                            objectName: "deleteButton"
                            visible: card.modelData.installed && !card.busy
                            text: App.tr("ai-model-delete", App.revision)
                            onClicked: {
                                root.pending = card.modelData
                                remove.open()
                            }
                        }
                    }
                }
            }
        }
        Txt {
            visible: root.on
            text: App.trArgs("ai-usage", JSON.stringify({ size: Util.bytesText(root.tr.usageBytes || 0) }), App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
    }
}
