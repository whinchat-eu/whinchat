import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The question before an appointment is written: it names the account, the calendar, the title
// and the time (and for a change what it is now), and nothing is sent before "Create", "Save
// change" or "Delete" is pressed. It shows the proposal the core made (`Calendar.editJson`);
// the button hands the proposal's token back, which is the only way to a write. Escape and
// "Cancel" drop the proposal.
AppDialog {
    id: root
    // The waiting proposal of the core, or null.
    property var pending: null
    readonly property string op: pending ? pending.op : "create"
    readonly property alias confirmButton: confirm
    readonly property alias cancelButton: cancel

    title: App.tr("calendar-confirm-title-" + op, App.revision)
    preferredWidth: Theme.px(520)
    // Not closed by a click outside: a write is not decided by an accident.
    closePolicy: Popup.CloseOnEscape
    property bool answered: false

    onPendingChanged: {
        if (pending) {
            answered = false
            open()
        } else {
            close()
        }
    }
    // Closed without an answer (Escape): the proposal is dropped.
    onClosed: if (!answered && pending) Calendar.cancelEdit()
    onOpened: cancel.forceActiveFocus()

    // The days and times of an appointment of the proposal.
    function whenText(e) {
        const loc = Qt.locale(Util.language || "en")
        if (e.allDay) {
            const day = ms => { const d = new Date(ms); return new Date(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate()) }
            const first = day(e.startMs)
            const last = day(e.endMs - 86400000)
            const f = d => d.toLocaleDateString(loc, Locale.LongFormat)
            return (last.getTime() > first.getTime() ? f(first) + " – " + f(last) : f(first)) + ", " + App.tr("calendar-all-day", App.revision)
        }
        const f = ms => new Date(ms).toLocaleDateString(loc, Locale.LongFormat)
        const same = Util.sameDay(e.startMs, e.endMs)
        return f(e.startMs) + ", " + Util.clockTime(e.startMs) + " – " + (same ? "" : f(e.endMs) + ", ") + Util.clockTime(e.endMs)
    }
    function line(key, args) {
        return App.trArgs(key, JSON.stringify(args), App.revision)
    }
    readonly property string accountLine: pending ? line("calendar-confirm-account", { account: pending.accountLabel }) : ""
    readonly property string calendarLine: pending && pending.calendar !== "" ? line("calendar-confirm-calendar", { calendar: pending.calendar }) : ""
    readonly property string titleLine: pending ? line("calendar-confirm-what", { title: pending.event.title }) : ""
    readonly property string whenLine: pending ? line("calendar-confirm-when", { when: whenText(pending.event) }) : ""
    readonly property string placeLine: pending && pending.event.location !== "" ? line("calendar-confirm-place", { place: pending.event.location }) : ""
    readonly property string beforeLine: pending && pending.before
        ? line("calendar-confirm-before", { title: pending.before.title, when: whenText(pending.before) }) : ""

    Rectangle {
        Layout.fillWidth: true
        implicitHeight: facts.implicitHeight + 2 * Theme.s3
        radius: Theme.radiusM
        color: Theme.card
        border.width: 1
        border.color: root.op === "delete" ? Theme.danger : Theme.line
        Rectangle {
            width: Theme.px(6)
            height: parent.height
            radius: Theme.radiusM
            color: root.pending ? root.pending.color : "transparent"
        }
        ColumnLayout {
            id: facts
            x: Theme.px(6) + Theme.s3
            y: Theme.s3
            width: parent.width - x - Theme.s3
            spacing: Theme.s1
            Txt {
                text: root.accountLine
                font.bold: true
                Layout.fillWidth: true
                Accessible.name: text
            }
            Txt {
                visible: text !== ""
                text: root.calendarLine
                Layout.fillWidth: true
                Accessible.name: text
            }
            Txt {
                text: root.titleLine
                font.bold: true
                Layout.fillWidth: true
                Accessible.name: text
            }
            Txt {
                text: root.whenLine
                Layout.fillWidth: true
                Accessible.name: text
            }
            Txt {
                visible: text !== ""
                text: root.placeLine
                Layout.fillWidth: true
                Accessible.name: text
            }
            Txt {
                visible: text !== ""
                text: root.beforeLine
                color: Theme.muted
                Layout.fillWidth: true
                Accessible.name: text
            }
        }
    }
    Txt {
        text: root.pending ? root.line("calendar-confirm-note-" + root.op, { account: root.pending.accountLabel }) : ""
        color: root.op === "delete" ? Theme.danger : Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
        Accessible.role: Accessible.StaticText
        Accessible.name: text
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        spacing: Theme.s2
        Item { Layout.fillWidth: true }
        AppButton {
            id: cancel
            text: App.tr("dialog-cancel", App.revision)
            onClicked: {
                root.answered = true
                Calendar.cancelEdit()
                root.close()
            }
        }
        AppButton {
            id: confirm
            kind: root.op === "delete" ? "danger" : "primary"
            text: App.tr("calendar-confirm-" + root.op, App.revision)
            onClicked: {
                const token = root.pending ? root.pending.token : ""
                root.answered = true
                Calendar.confirmEdit(token)
                root.close()
            }
        }
    }
}
