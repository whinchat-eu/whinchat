import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The do-not-disturb times of one area: a list of rules, each with weekdays and a start and
// an end (local time; an end before the start runs over midnight). Every change goes out
// as the whole list through `Notifications.setSchedule`.
ColumnLayout {
    id: root
    property string areaId
    property var rules: []   // [{days: [1..7], start: "22:00", end: "07:00"}]
    // false: the list is not an area's do-not-disturb schedule; the owner takes it from `saved`.
    property bool direct: true
    signal saved(var list)
    spacing: Theme.s2

    function save(list) {
        if (direct)
            Notifications.setSchedule(areaId, JSON.stringify(list))
        saved(list)
    }
    function copy() {
        return JSON.parse(JSON.stringify(rules))
    }
    function validTime(t) {
        return /^([01]?\d|2[0-3]):[0-5]\d$/.test(t)
    }
    function padded(t) {
        return t.length === 4 ? "0" + t : t
    }

    Txt {
        visible: root.rules.length === 0
        text: App.tr("notify-schedule-empty", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Repeater {
        model: root.rules.length
        delegate: Rectangle {
            id: rule
            required property int index
            readonly property var entry: root.rules[index] || ({ days: [], start: "", end: "" })
            Layout.fillWidth: true
            implicitHeight: col.implicitHeight + 2 * Theme.s2
            radius: Theme.radiusM
            color: Theme.canvas
            border.color: Theme.line
            ColumnLayout {
                id: col
                anchors.fill: parent
                anchors.margins: Theme.s2
                spacing: Theme.s2
                Flow {
                    Layout.fillWidth: true
                    spacing: Theme.s1
                    Repeater {
                        model: 7
                        delegate: ChoiceButton {
                            required property int index
                            readonly property int day: index + 1
                            implicitWidth: Math.max(Theme.control, Theme.px(52))
                            label: App.tr("notify-day-" + day, App.revision)
                            on: rule.entry.days.indexOf(day) >= 0
                            Accessible.role: Accessible.CheckBox
                            Accessible.name: App.tr("notify-day-full-" + day, App.revision)
                            onClicked: {
                                const list = root.copy()
                                const days = list[rule.index].days
                                const at = days.indexOf(day)
                                if (at >= 0 && days.length > 1)
                                    days.splice(at, 1)
                                else if (at < 0)
                                    days.push(day)
                                else
                                    return
                                days.sort()
                                root.save(list)
                            }
                        }
                    }
                }
                RowLayout {
                    spacing: Theme.s2
                    Txt {
                        text: App.tr("notify-rule-start", App.revision)
                        color: Theme.muted
                    }
                    CommitField {
                        implicitWidth: Theme.px(84)
                        value: rule.entry.start
                        horizontalAlignment: TextInput.AlignHCenter
                        placeholderText: App.tr("notify-rule-time-hint", App.revision)
                        Accessible.name: App.tr("notify-rule-start", App.revision)
                        onCommitted: t => {
                            if (!root.validTime(t))
                                return
                            const list = root.copy()
                            list[rule.index].start = root.padded(t)
                            root.save(list)
                        }
                    }
                    Txt {
                        text: App.tr("notify-rule-end", App.revision)
                        color: Theme.muted
                    }
                    CommitField {
                        implicitWidth: Theme.px(84)
                        value: rule.entry.end
                        horizontalAlignment: TextInput.AlignHCenter
                        placeholderText: App.tr("notify-rule-time-hint", App.revision)
                        Accessible.name: App.tr("notify-rule-end", App.revision)
                        onCommitted: t => {
                            if (!root.validTime(t))
                                return
                            const list = root.copy()
                            list[rule.index].end = root.padded(t)
                            root.save(list)
                        }
                    }
                    Item { Layout.fillWidth: true }
                    IconButton {
                        glyph: "x"
                        tip: App.tr("notify-rule-remove", App.revision)
                        onClicked: {
                            const list = root.copy()
                            list.splice(rule.index, 1)
                            root.save(list)
                        }
                    }
                }
            }
        }
    }
    AppButton {
        glyph: "plus"
        text: App.tr("notify-rule-add", App.revision)
        onClicked: {
            const list = root.copy()
            list.push({ days: [1, 2, 3, 4, 5], start: "22:00", end: "07:00" })
            root.save(list)
        }
    }
}
