import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQuick.Dialogs
import eu.whinchat.app
import "SchedText.js" as T

// "Send later": keeps the message of the composer, with files, until a time the person picks.
// The core stores it encrypted and sends it when the time comes, but only while Whinchat is
// running; the dialog says so. Nothing leaves the computer here.
AppDialog {
    id: root
    property string account: ""
    property string conv: ""
    property string text: ""
    property string pickedJson: "[]"
    property string replyTo: ""
    // What the account's service takes: files, and the largest one in bytes.
    property bool canAttach: false
    property double maxBytes: 0
    property var files: []
    // The token of the add that waits for its answer; "" when none.
    property string token: ""
    property string error: ""
    readonly property bool stored: Scheduler.status === "stored"
    readonly property bool ready: time.ms > 0 && token === "" && (text.trim() !== "" || files.length > 0)
    readonly property alias timePicker: time
    readonly property alias scheduleButton: schedule
    signal scheduled

    title: App.tr("sched-title", App.revision)
    preferredWidth: Theme.px(520)

    function startFor(accountId, convId, body, picked, replyId, attach, limit) {
        account = accountId
        conv = convId
        text = body
        pickedJson = picked
        replyTo = replyId
        canAttach = attach
        maxBytes = limit
        files = []
        error = ""
        token = ""
        time.reset()
        open()
    }
    function submit() {
        if (!ready)
            return
        error = ""
        token = String(Date.now()) + "-" + Math.floor(Math.random() * 1e9)
        Scheduler.add(token, account, conv, text, pickedJson, replyTo, JSON.stringify(files.map(String)), time.ms)
    }
    function removeFile(i) {
        files = files.filter((f, at) => at !== i)
    }
    function nameOf(url) {
        const s = String(url)
        return decodeURIComponent(s.slice(s.lastIndexOf("/") + 1))
    }

    Connections {
        target: Scheduler
        function onResultJsonChanged() {
            const r = Util.parseObject(Scheduler.resultJson)
            if (!r || r.token !== root.token || root.token === "")
                return
            root.token = ""
            Scheduler.clearResult()
            if (r.ok === true) {
                root.close()
                root.scheduled()
            } else {
                root.error = r.error || "sched-error-io"
            }
        }
    }
    FileDialog {
        id: picker
        fileMode: FileDialog.OpenFiles
        title: App.tr("attach-choose-title", App.revision)
        onAccepted: root.files = root.files.concat(selectedFiles.map(String)).slice(0, 10)
    }

    Txt {
        text: App.tr("sched-text", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
    }
    Txt {
        objectName: "bodyPreview"
        text: root.text.trim() === "" ? App.tr("sched-no-text", App.revision) : Util.shortText(root.text, 240)
        Layout.fillWidth: true
        maximumLineCount: 4
        elide: Text.ElideRight
    }
    ColumnLayout {
        visible: root.canAttach && root.stored
        Layout.fillWidth: true
        spacing: Theme.s1
        Repeater {
            model: root.files
            delegate: RowLayout {
                required property var modelData
                required property int index
                Layout.fillWidth: true
                Icon {
                    name: "paperclip"
                    color: Theme.muted
                }
                Txt {
                    text: root.nameOf(parent.modelData)
                    elide: Text.ElideMiddle
                    wrapMode: Text.NoWrap
                    Layout.fillWidth: true
                }
                IconButton {
                    glyph: "x"
                    tip: App.tr("sched-file-remove", App.revision)
                    onClicked: root.removeFile(parent.index)
                }
            }
        }
        AppButton {
            objectName: "addFile"
            glyph: "paperclip"
            text: App.tr("sched-add-file", App.revision)
            enabled: root.files.length < 10
            onClicked: picker.open()
        }
        Txt {
            text: App.trArgs("sched-file-limit", JSON.stringify({ size: Util.bytesText(root.maxBytes) }), App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
    }
    Txt {
        text: App.tr("sched-when", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
    }
    SchedTime {
        id: time
        Layout.fillWidth: true
    }
    Txt {
        objectName: "runningNote"
        text: App.tr("sched-running-note", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        objectName: "storeNote"
        visible: !root.stored
        text: App.tr(Scheduler.status === "rolledback" ? "sched-note-rolledback" : (Scheduler.status === "unreadable" ? "sched-note-unreadable" : "sched-note-memory"), App.revision)
        color: Theme.warn
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        objectName: "addError"
        visible: root.error !== ""
        text: root.error === "" ? "" : App.tr(root.error, App.revision)
        color: Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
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
            id: schedule
            kind: "primary"
            glyph: "clock"
            text: App.tr("sched-schedule", App.revision)
            enabled: root.ready
            onClicked: root.submit()
        }
    }
}
