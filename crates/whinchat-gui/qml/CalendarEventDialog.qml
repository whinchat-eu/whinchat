import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "CalendarEdit.js" as E

// The form for a new or a changed appointment. It sends nothing by itself: "Review" asks the
// core for a proposal (`Calendar.proposeEdit`), and the confirmation dialog that follows names the
// account, the title and the time before anything is written. Dates are typed as YYYY-MM-DD and
// times as HH:MM (local time); an all-day appointment has a first and a last day.
AppDialog {
    id: root
    // The accounts that may be edited: [{ key, label, abbr, color }].
    property var accounts: []
    // "create" or "update"
    property string op: "create"
    property string account: ""
    property string eventId: ""
    // "", "title", "date", "time" or "order": what is wrong with the form.
    property string error: ""
    readonly property bool isNew: op === "create"
    readonly property alias titleInput: titleField
    readonly property alias startDateInput: startDate
    readonly property alias startTimeInput: startTime
    readonly property alias endDateInput: endDate
    readonly property alias endTimeInput: endTime
    readonly property alias placeInput: placeField
    readonly property alias allDaySwitch: allDay
    readonly property alias reviewButton: review

    title: App.tr(isNew ? "calendar-edit-title-new" : "calendar-edit-title-change", App.revision)
    preferredWidth: Theme.px(520)
    signal deleteAsked(string account, string eventId)

    function load(f) {
        titleField.text = f.title
        placeField.text = f.location
        allDay.value = f.allDay
        startDate.text = f.startDate
        startTime.text = f.startTime
        endDate.text = f.endDate
        endTime.text = f.endTime
        error = ""
    }
    // A new appointment in `account` on the local day of `ms`.
    function startNew(accountKey, ms) {
        op = "create"
        account = accountKey
        eventId = ""
        load(E.newFields(ms, Date.now()))
        open()
    }
    // Changes the appointment `e` of the agenda JSON.
    function startChange(e) {
        op = "update"
        account = e.account
        eventId = e.id
        load(E.fieldsOf(e))
        open()
    }
    function fields() {
        return { title: titleField.text, location: placeField.text, allDay: allDay.value, startDate: startDate.text,
                 startTime: startTime.text, endDate: endDate.text, endTime: endTime.text }
    }
    function submit() {
        const r = E.toDraft(fields())
        if (!r.ok) {
            error = r.error
            return
        }
        error = ""
        Calendar.proposeEdit(op, account, eventId, JSON.stringify(r.draft))
        close()
    }

    onOpened: titleField.forceActiveFocus()

    ColumnLayout {
        visible: root.isNew && root.accounts.length > 1
        Layout.fillWidth: true
        spacing: Theme.s1
        Txt {
            text: App.tr("calendar-edit-account", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
        }
        Flow {
            Layout.fillWidth: true
            spacing: Theme.s2
            Accessible.role: Accessible.RadioButton
            Repeater {
                model: root.accounts
                delegate: ChoiceButton {
                    required property var modelData
                    label: modelData.abbr + "  " + modelData.label
                    on: root.account === modelData.key
                    Accessible.name: modelData.label
                    onClicked: root.account = modelData.key
                }
            }
        }
    }
    Txt {
        visible: !root.isNew || root.accounts.length <= 1
        text: {
            const a = root.accounts.find(x => x.key === root.account)
            return a ? a.abbr + "  " + a.label : ""
        }
        font.bold: true
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("calendar-edit-title", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
    }
    InputField {
        id: titleField
        Layout.fillWidth: true
        maximumLength: 200
        invalid: root.error === "title"
        Accessible.name: App.tr("calendar-edit-title", App.revision)
        onAccepted: root.submit()
    }
    Txt {
        text: App.tr("calendar-edit-place", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
    }
    InputField {
        id: placeField
        Layout.fillWidth: true
        maximumLength: 200
        Accessible.name: App.tr("calendar-edit-place", App.revision)
        onAccepted: root.submit()
    }
    SwitchRow {
        id: allDay
        Layout.fillWidth: true
        label: App.tr("calendar-edit-all-day", App.revision)
        onToggledTo: on => value = on
    }
    GridLayout {
        Layout.fillWidth: true
        columns: 2
        columnSpacing: Theme.s3
        rowSpacing: Theme.s1
        Txt {
            text: App.tr("calendar-edit-start-date", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
        }
        Txt {
            visible: !allDay.value
            text: App.tr("calendar-edit-start-time", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
        }
        InputField {
            id: startDate
            Layout.fillWidth: true
            placeholderText: App.tr("calendar-edit-date-hint", App.revision)
            invalid: root.error === "date" || root.error === "order"
            Accessible.name: App.tr("calendar-edit-start-date", App.revision)
            onAccepted: root.submit()
        }
        InputField {
            id: startTime
            visible: !allDay.value
            Layout.fillWidth: true
            placeholderText: App.tr("calendar-edit-time-hint", App.revision)
            invalid: root.error === "time" || root.error === "order"
            Accessible.name: App.tr("calendar-edit-start-time", App.revision)
            onAccepted: root.submit()
        }
        Txt {
            text: App.tr(allDay.value ? "calendar-edit-last-day" : "calendar-edit-end-date", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
        }
        Txt {
            visible: !allDay.value
            text: App.tr("calendar-edit-end-time", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
        }
        InputField {
            id: endDate
            Layout.fillWidth: true
            placeholderText: App.tr("calendar-edit-date-hint", App.revision)
            invalid: root.error === "date" || root.error === "order"
            Accessible.name: App.tr(allDay.value ? "calendar-edit-last-day" : "calendar-edit-end-date", App.revision)
            onAccepted: root.submit()
        }
        InputField {
            id: endTime
            visible: !allDay.value
            Layout.fillWidth: true
            placeholderText: App.tr("calendar-edit-time-hint", App.revision)
            invalid: root.error === "time" || root.error === "order"
            Accessible.name: App.tr("calendar-edit-end-time", App.revision)
            onAccepted: root.submit()
        }
    }
    Txt {
        visible: root.error !== ""
        text: root.error === "" ? "" : App.tr("calendar-edit-error-" + root.error, App.revision)
        color: Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
    }
    Txt {
        text: App.tr("calendar-edit-review-note", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        spacing: Theme.s2
        AppButton {
            visible: !root.isNew
            text: App.tr("calendar-edit-delete", App.revision)
            onClicked: {
                root.close()
                root.deleteAsked(root.account, root.eventId)
            }
        }
        Item { Layout.fillWidth: true }
        AppButton {
            text: App.tr("dialog-cancel", App.revision)
            onClicked: root.close()
        }
        AppButton {
            id: review
            kind: "primary"
            text: App.tr("calendar-edit-review", App.revision)
            onClicked: root.submit()
        }
    }
}
