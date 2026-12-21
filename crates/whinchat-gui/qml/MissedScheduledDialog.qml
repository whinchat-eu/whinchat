import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "SchedText.js" as T

// One question for everything that was due while Whinchat was not running (or could not send),
// and for sends that may or may not have arrived before a crash. Nothing is sent unless the
// person clicks it; "Decide later" leaves every item as it is (the list still shows them).
AppDialog {
    id: root
    readonly property var items: Util.parse(Scheduler.missedJson)
    // The ids shown at the last "Decide later": the dialog does not come back for the same set.
    property string dismissed: ""
    readonly property string key: items.map(i => i.id).join(",")
    readonly property alias laterButton: later

    title: App.tr("sched-missed-title", App.revision)
    preferredWidth: Theme.px(620)

    // Looks at the items; opens when there is a set the person has not put off.
    function check() {
        if (items.length === 0) {
            if (opened)
                close()
            dismissed = ""
            return
        }
        if (!opened && key !== dismissed)
            open()
    }
    function presetMs(id) {
        const p = Util.parse(Scheduler.presets()).find(x => x.id === id)
        return p ? p.ms : 0
    }
    onKeyChanged: check()
    onClosed: dismissed = key
    Component.onCompleted: Qt.callLater(check)

    Txt {
        text: App.trArgs("sched-missed-intro", JSON.stringify({ n: root.items.length }), App.revision)
        Layout.fillWidth: true
    }
    Repeater {
        model: root.items
        delegate: Rectangle {
            id: card
            required property var modelData
            readonly property var item: modelData
            objectName: "missed-" + item.id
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
                }
                Txt {
                    text: App.trArgs(card.item.phase === "uncertain" ? "sched-missed-was" : "sched-due", JSON.stringify({ when: T.whenText(card.item.dueMs, App.language) }), App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
                Txt {
                    visible: card.item.text !== ""
                    text: Util.shortText(card.item.text, 300)
                    maximumLineCount: 3
                    elide: Text.ElideRight
                    Layout.fillWidth: true
                }
                Txt {
                    visible: card.item.files.length > 0
                    readonly property var names: T.fileNames(card.item.files, 3)
                    text: App.trArgs("sched-files", JSON.stringify({ n: card.item.files.length, names: names.shown.join(", "), more: names.more }), App.revision)
                    color: Theme.muted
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
                Flow {
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    AppButton {
                        objectName: "send"
                        glyph: "paper-plane-right"
                        text: App.tr(card.item.phase === "uncertain" ? "sched-send-again" : "sched-send-now", App.revision)
                        onClicked: Scheduler.resolve(card.item.id, "send", 0)
                    }
                    AppButton {
                        objectName: "in-1h"
                        text: App.tr("sched-preset-in-1h", App.revision)
                        onClicked: Scheduler.resolve(card.item.id, "reschedule", root.presetMs("in-1h"))
                    }
                    AppButton {
                        objectName: "tomorrow"
                        text: App.tr("sched-preset-tomorrow", App.revision)
                        onClicked: Scheduler.resolve(card.item.id, "reschedule", root.presetMs("tomorrow"))
                    }
                    AppButton {
                        objectName: "discard"
                        glyph: "trash"
                        text: App.tr(card.item.phase === "uncertain" ? "sched-dont-send" : "sched-discard", App.revision)
                        onClicked: Scheduler.resolve(card.item.id, "discard", 0)
                    }
                }
            }
        }
    }
    Txt {
        text: App.tr("sched-missed-later-note", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        Item { Layout.fillWidth: true }
        AppButton {
            id: later
            text: App.tr("sched-decide-later", App.revision)
            onClicked: root.close()
        }
    }
}
