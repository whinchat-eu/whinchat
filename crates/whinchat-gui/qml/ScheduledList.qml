import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "SchedText.js" as T

// The scheduled messages: when each goes out, where, what is in it and what became of it.
// A time and a text can be changed while nothing of the item went out; every item can be sent
// now or deleted. `Scheduler.itemsJson` is described in docs/gui-contract.md.
AppDialog {
    id: root
    readonly property var items: Util.parse(Scheduler.itemsJson)
    // The item whose time or text is being changed, and which of the two.
    property string editing: ""
    property string editKind: ""
    readonly property alias deleteDialog: confirmDelete

    title: App.tr("sched-list-title", App.revision)
    preferredWidth: Theme.px(660)

    function startEdit(item, kind) {
        editing = item.id
        editKind = kind
    }
    function stopEdit() {
        editing = ""
        editKind = ""
    }
    function saveTime(item, ms) {
        if (ms <= 0)
            return
        if (item.phase === "missed" || item.phase === "uncertain")
            Scheduler.resolve(item.id, "reschedule", ms)
        else
            Scheduler.setTime(item.id, ms)
        stopEdit()
    }
    function sendNow(item) {
        if (item.phase === "uncertain")
            Scheduler.resolve(item.id, "send", 0)
        else
            Scheduler.sendNow(item.id)
    }
    function canSend(item) {
        return item.phase === "waiting" || item.phase === "due" || item.phase === "missed"
            || item.phase === "failed" || item.phase === "uncertain"
    }
    function colorOf(phase) {
        const t = T.tone(phase)
        return t === "danger" ? Theme.danger : t === "warn" ? Theme.warn : Theme.muted
    }
    onClosed: stopEdit()

    Txt {
        objectName: "runningNote"
        text: App.tr("sched-running-note", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        objectName: "emptyNote"
        visible: root.items.length === 0
        text: App.tr("sched-list-empty", App.revision)
        Layout.fillWidth: true
    }
    Repeater {
        model: root.items
        delegate: Rectangle {
            id: card
            required property var modelData
            readonly property var item: modelData
            readonly property bool open: root.editing === item.id
            readonly property string kind: open ? root.editKind : ""
            // The editors start fresh each time they are opened.
            onKindChanged: {
                if (kind === "time")
                    time.reset()
                else if (kind === "text")
                    textEdit.text = item.text
            }
            objectName: "card-" + item.id
            Layout.fillWidth: true
            implicitHeight: col.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
            Accessible.role: Accessible.ListItem
            Accessible.name: item.title + ", " + T.whenText(item.dueMs, App.language) + ", " + App.tr("sched-phase-" + item.phase, App.revision)

            ColumnLayout {
                id: col
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s2
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    AccountDot {
                        accountColor: card.item.accountColor
                        abbr: card.item.accountLabel.slice(0, 2).toUpperCase()
                        label: card.item.accountLabel
                        size: Theme.px(14)
                        tip: false
                    }
                    Txt {
                        text: card.item.title
                        font.bold: true
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                    Txt {
                        objectName: "phase"
                        text: App.tr("sched-phase-" + card.item.phase, App.revision)
                        color: root.colorOf(card.item.phase)
                        font.bold: true
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                    }
                }
                Txt {
                    objectName: "due"
                    text: App.trArgs("sched-due", JSON.stringify({ when: T.whenText(card.item.dueMs, App.language) }), App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                Txt {
                    objectName: "reason"
                    visible: card.item.reason !== ""
                    text: card.item.reason === "" ? "" : App.tr("sched-reason-" + card.item.reason, App.revision)
                    color: root.colorOf(card.item.phase)
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                Txt {
                    objectName: "uncertain"
                    visible: card.item.phase === "uncertain"
                    text: App.tr("sched-uncertain-note", App.revision)
                    color: Theme.warn
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                Txt {
                    objectName: "body"
                    visible: card.item.text !== "" && !(card.open && root.editKind === "text")
                    text: Util.shortText(card.item.text, 300)
                    maximumLineCount: 3
                    elide: Text.ElideRight
                    Layout.fillWidth: true
                }
                Txt {
                    objectName: "files"
                    visible: card.item.files.length > 0
                    readonly property var names: T.fileNames(card.item.files, 3)
                    text: App.trArgs("sched-files", JSON.stringify({ n: card.item.files.length, names: names.shown.join(", "), more: names.more }), App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                Txt {
                    visible: card.item.progress > 0 && card.item.phase !== "uncertain"
                    text: App.trArgs("sched-progress", JSON.stringify({ done: card.item.progress, total: card.item.parts }), App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                ColumnLayout {
                    visible: card.open && root.editKind === "time"
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    SchedTime {
                        id: time
                        objectName: "timePicker"
                        Layout.fillWidth: true
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Theme.s2
                        Item { Layout.fillWidth: true }
                        AppButton {
                            text: App.tr("dialog-cancel", App.revision)
                            onClicked: root.stopEdit()
                        }
                        AppButton {
                            objectName: "saveTime"
                            kind: "primary"
                            text: App.tr("sched-save", App.revision)
                            enabled: time.ms > 0
                            onClicked: root.saveTime(card.item, time.ms)
                        }
                    }
                }
                ColumnLayout {
                    visible: card.open && root.editKind === "text"
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    TextArea {
                        id: textEdit
                        Layout.fillWidth: true
                        wrapMode: TextEdit.Wrap
                        selectByMouse: true
                        font.family: Theme.fontFamily
                        font.pixelSize: Theme.fontBody
                        color: Theme.text
                        Accessible.name: App.tr("sched-text", App.revision)
                        background: Rectangle {
                            radius: Theme.radiusM
                            color: Theme.panel
                            border.color: textEdit.activeFocus ? Theme.focus : Theme.outline
                        }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Theme.s2
                        Item { Layout.fillWidth: true }
                        AppButton {
                            text: App.tr("dialog-cancel", App.revision)
                            onClicked: root.stopEdit()
                        }
                        AppButton {
                            objectName: "saveText"
                            kind: "primary"
                            text: App.tr("sched-save", App.revision)
                            enabled: textEdit.text.trim() !== "" || card.item.files.length > 0
                            onClicked: {
                                Scheduler.setText(card.item.id, textEdit.text)
                                root.stopEdit()
                            }
                        }
                    }
                }
                Flow {
                    visible: !card.open
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    AppButton {
                        objectName: "changeTime"
                        visible: card.item.editable || card.item.phase === "missed" || card.item.phase === "uncertain"
                        text: App.tr("sched-change-time", App.revision)
                        onClicked: root.startEdit(card.item, "time")
                    }
                    AppButton {
                        objectName: "changeText"
                        visible: card.item.editable && card.item.text !== ""
                        text: App.tr("sched-change-text", App.revision)
                        onClicked: root.startEdit(card.item, "text")
                    }
                    AppButton {
                        objectName: "sendNow"
                        visible: root.canSend(card.item)
                        glyph: "paper-plane-right"
                        text: App.tr(card.item.phase === "uncertain" ? "sched-send-again" : "sched-send-now", App.revision)
                        onClicked: root.sendNow(card.item)
                    }
                    AppButton {
                        objectName: "delete"
                        visible: card.item.phase !== "sending"
                        glyph: "trash"
                        text: App.tr("sched-delete", App.revision)
                        onClicked: {
                            confirmDelete.itemId = card.item.id
                            confirmDelete.open()
                        }
                    }
                }
            }
        }
    }
    ConfirmDialog {
        id: confirmDelete
        property string itemId: ""
        title: App.tr("sched-delete-title", App.revision)
        message: App.tr("sched-delete-message", App.revision)
        confirmText: App.tr("sched-delete", App.revision)
        danger: true
        onConfirmed: Scheduler.cancel(itemId)
    }
}
