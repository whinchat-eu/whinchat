import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "CalendarEdit.js" as E

// "Reply later" for a conversation (and perhaps one of its messages): when to be reminded, or
// no reminder at all (only the mark). With `snooze` it moves the reminder of a mark that
// exists. Times are typed as YYYY-MM-DD and HH:MM in local time. Everything stays on this
// computer; nothing is marked read or sent to the account's service.
AppDialog {
    id: root
    property string accountId: ""
    property string convId: ""
    property string messageId: ""
    property string convTitle: ""
    property bool snooze: false
    // The mark exists already (set from Quick.laterOf).
    property bool existing: false
    // "", "format" or "past": what is wrong with the typed time.
    property string error: ""
    readonly property alias dateInput: dateField
    readonly property alias timeInput: timeField

    title: App.tr(snooze ? "later-snooze-title" : "later-set-title", App.revision)
    preferredWidth: Theme.px(480)

    function prepare(account, conv, message, name, snoozing) {
        accountId = account
        convId = conv
        messageId = message || ""
        convTitle = name || ""
        snooze = snoozing
        error = ""
        existing = Quick.laterOf(account, conv) !== ""
        // The typed time starts at tomorrow 09:00.
        const t = new Date()
        t.setDate(t.getDate() + 1)
        t.setHours(9, 0, 0, 0)
        dateField.text = E.dateText(t.getTime())
        timeField.text = E.timeText(t.getTime())
    }
    function startMark(account, conv, message, name) {
        prepare(account, conv, message, name, false)
        open()
    }
    function startSnooze(account, conv, name) {
        prepare(account, conv, "", name, true)
        open()
    }
    function pick(when, atMs) {
        if (snooze)
            Quick.laterSnooze(accountId, convId, when, atMs || 0)
        else
            Quick.laterSet(accountId, convId, messageId, when, atMs || 0)
        close()
    }
    // The typed time in milliseconds, -1 when the date or the time does not read.
    function customMs() {
        const d = E.parseDate(dateField.text)
        const m = E.parseTime(timeField.text)
        if (!d || m < 0)
            return -1
        return new Date(d[0], d[1] - 1, d[2], Math.floor(m / 60), m % 60, 0, 0).getTime()
    }
    function submitCustom() {
        const ms = customMs()
        if (ms < 0) {
            error = "format"
            return
        }
        if (ms <= Date.now()) {
            error = "past"
            return
        }
        error = ""
        pick("custom", ms)
    }
    onOpened: firstChoice.forceActiveFocus()

    Txt {
        text: root.convTitle
        font.bold: true
        elide: Text.ElideRight
        wrapMode: Text.NoWrap
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("later-set-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Flow {
        Layout.fillWidth: true
        spacing: Theme.s2
        AppButton {
            id: firstChoice
            text: App.tr("later-in-1h", App.revision)
            onClicked: root.pick("1h", 0)
        }
        AppButton {
            text: App.tr("later-in-3h", App.revision)
            onClicked: root.pick("3h", 0)
        }
        AppButton {
            text: App.tr("later-evening", App.revision)
            onClicked: root.pick("evening", 0)
        }
        AppButton {
            text: App.tr("later-tomorrow", App.revision)
            onClicked: root.pick("tomorrow", 0)
        }
        AppButton {
            visible: !root.snooze
            text: App.tr("later-no-reminder", App.revision)
            onClicked: root.pick("none", 0)
        }
    }
    Txt {
        text: App.tr("later-custom", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
    }
    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.s2
        InputField {
            id: dateField
            Layout.fillWidth: true
            placeholderText: App.tr("calendar-edit-date-hint", App.revision)
            invalid: root.error !== ""
            Accessible.name: App.tr("later-custom-date", App.revision)
            onAccepted: root.submitCustom()
        }
        InputField {
            id: timeField
            Layout.preferredWidth: Theme.px(110)
            placeholderText: App.tr("calendar-edit-time-hint", App.revision)
            invalid: root.error !== ""
            Accessible.name: App.tr("later-custom-time", App.revision)
            onAccepted: root.submitCustom()
        }
        AppButton {
            text: App.tr(root.snooze ? "later-snooze" : "later-set", App.revision)
            kind: "primary"
            onClicked: root.submitCustom()
        }
    }
    Txt {
        visible: root.error !== ""
        text: App.tr(root.error === "past" ? "later-error-past" : "later-error-format", App.revision)
        color: Theme.danger
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    AppButton {
        visible: root.existing && !root.snooze
        text: App.tr("later-done", App.revision)
        glyph: "check"
        onClicked: {
            Quick.laterDone(root.accountId, root.convId)
            root.close()
        }
    }
}
