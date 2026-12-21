import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "CalendarEdit.js" as E
import "SchedText.js" as T

// Picks the time of a scheduled message: the presets of the core and a date and time typed in
// the local zone. The core turns the local date and time into a moment (zone, summer time), so
// the time shown below is the one that is kept. `ms` is 0 while there is no valid choice.
ColumnLayout {
    id: root
    property double ms: 0
    // The typed time does not exist (summer time starts): it moves to the next valid time.
    property bool shifted: false
    // The typed time happens twice (summer time ends): the first one is used.
    property bool ambiguous: false
    // "", "date", "time", "past" or "far" (more than 366 days ahead, the limit of the store)
    property string error: ""
    property var presets: []
    property string preset: ""
    readonly property alias dateInput: dateField
    readonly property alias timeInput: timeField

    spacing: Theme.s2

    // Starts fresh: the presets of this moment, nothing chosen, the fields at the next full hour.
    function reset() {
        presets = Util.parse(Scheduler.presets())
        preset = ""
        ms = 0
        shifted = false
        ambiguous = false
        error = ""
        const next = Math.ceil((Date.now() + 60000) / 3600000) * 3600000
        dateField.text = E.dateText(next)
        timeField.text = E.timeText(next)
        typed()
    }
    function choose(p) {
        preset = p.id
        ms = p.ms
        shifted = false
        ambiguous = false
        error = ""
        dateField.text = E.dateText(p.ms)
        timeField.text = E.timeText(p.ms)
    }
    // Reads the typed date and time.
    function typed() {
        preset = ""
        shifted = false
        ambiguous = false
        const d = E.parseDate(dateField.text)
        if (!d) {
            ms = 0
            error = "date"
            return
        }
        const t = E.parseTime(timeField.text)
        if (t < 0) {
            ms = 0
            error = "time"
            return
        }
        const r = Util.parseObject(Scheduler.resolveLocal(d[0], d[1], d[2], Math.floor(t / 60), t % 60))
        if (!r || r.ok !== true) {
            ms = 0
            error = "date"
            return
        }
        if (r.ms <= Date.now()) {
            ms = 0
            error = "past"
            return
        }
        if (r.ms > Date.now() + 366 * 86400000) {
            ms = 0
            error = "far"
            return
        }
        error = ""
        ms = r.ms
        shifted = r.shifted === true
        ambiguous = r.ambiguous === true
    }

    Component.onCompleted: reset()

    Flow {
        Layout.fillWidth: true
        spacing: Theme.s2
        Accessible.role: Accessible.RadioButton
        Accessible.name: App.tr("sched-when", App.revision)
        Repeater {
            model: root.presets
            delegate: ChoiceButton {
                required property var modelData
                objectName: "preset-" + modelData.id
                label: App.tr("sched-preset-" + modelData.id, App.revision)
                on: root.preset === modelData.id
                Accessible.description: T.whenText(modelData.ms, App.language)
                onClicked: root.choose(modelData)
            }
        }
    }
    GridLayout {
        Layout.fillWidth: true
        columns: 2
        columnSpacing: Theme.s3
        rowSpacing: Theme.s1
        Txt {
            text: App.tr("sched-date", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
        }
        Txt {
            text: App.tr("sched-time", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
        }
        InputField {
            id: dateField
            Layout.fillWidth: true
            placeholderText: App.tr("calendar-edit-date-hint", App.revision)
            invalid: root.error === "date"
            Accessible.name: App.tr("sched-date", App.revision)
            onTextEdited: root.typed()
        }
        InputField {
            id: timeField
            Layout.fillWidth: true
            placeholderText: App.tr("calendar-edit-time-hint", App.revision)
            invalid: root.error === "time" || root.error === "past" || root.error === "far"
            Accessible.name: App.tr("sched-time", App.revision)
            onTextEdited: root.typed()
        }
    }
    Txt {
        objectName: "timeResult"
        visible: root.ms > 0
        text: App.trArgs("sched-will-send", JSON.stringify({ when: T.whenText(root.ms, App.language) }), App.revision)
        font.bold: true
        Layout.fillWidth: true
        Accessible.name: text
    }
    Txt {
        objectName: "timeShifted"
        visible: root.ms > 0 && root.shifted
        text: App.tr("sched-time-shifted", App.revision)
        color: Theme.warn
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        objectName: "timeAmbiguous"
        visible: root.ms > 0 && root.ambiguous
        text: App.tr("sched-time-ambiguous", App.revision)
        color: Theme.warn
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Txt {
        objectName: "timeError"
        visible: root.error !== ""
        text: root.error === "" ? "" : App.tr("sched-error-time-" + root.error, App.revision)
        color: Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
    }
}
