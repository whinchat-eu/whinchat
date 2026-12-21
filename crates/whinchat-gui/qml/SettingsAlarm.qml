import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// Alarm mode: the contacts, senders and keywords the person names break through do not disturb,
// a pause, the quiet hours, a muted conversation and a focus profile. Off until switched on.
// Keywords are plain words (no patterns). A notification still respects "no message text".
SettingsPage {
    id: root
    title: App.tr("settings-page-alarm", App.revision)
    signal contactsRequested

    readonly property var alarm: Util.parseObject(Focus.alarmJson)
        || ({ enabled: false, sound: false, contacts: [], senders: [], keywords: [] })
    readonly property var book: Util.parseObject(Contacts.json) || ({ entries: [] })
    readonly property bool shown: visible
    readonly property alias keywordField: keyword
    onShownChanged: Contacts.activate(shown)

    function contactName(id) {
        const e = book.entries.find(x => x.id === id)
        return e ? e.name : id
    }
    function addKeyword() {
        const t = keyword.text.trim()
        if (t === "")
            return
        Focus.addKeyword(t, whole.wholeWord)
        keyword.text = ""
    }

    Txt {
        text: App.tr("alarm-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("alarm-enable", App.revision)
        hint: App.tr("alarm-enable-hint", App.revision)
        value: root.alarm.enabled
        onToggledTo: on => Focus.setAlarmEnabled(on)
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("alarm-sound", App.revision)
        hint: App.tr("alarm-sound-hint", App.revision)
        value: root.alarm.sound
        onToggledTo: on => Focus.setAlarmSound(on)
    }
    Txt {
        text: App.tr("alarm-breaks", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }

    Txt {
        text: App.tr("alarm-contacts", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Accessible.role: Accessible.Heading
    }
    Repeater {
        model: root.alarm.contacts
        delegate: RowLayout {
            required property string modelData
            Layout.fillWidth: true
            Txt {
                text: root.contactName(modelData)
                Layout.fillWidth: true
            }
            IconButton {
                glyph: "x"
                tip: App.tr("alarm-remove", App.revision)
                onClicked: Focus.setAlarmContact(modelData, false)
            }
        }
    }
    Repeater {
        model: root.alarm.senders
        delegate: RowLayout {
            required property var modelData
            Layout.fillWidth: true
            Txt {
                text: (modelData.name || modelData.person) + " · " + modelData.account
                Layout.fillWidth: true
                elide: Text.ElideRight
                wrapMode: Text.NoWrap
            }
            IconButton {
                glyph: "x"
                tip: App.tr("alarm-remove", App.revision)
                onClicked: Focus.setAlarmSender(modelData.account, modelData.person, "", false)
            }
        }
    }
    Txt {
        visible: root.alarm.contacts.length === 0 && root.alarm.senders.length === 0
        text: App.tr("alarm-contacts-empty", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    AppButton {
        text: App.tr("alarm-choose-contacts", App.revision)
        onClicked: root.contactsRequested()
    }

    Txt {
        text: App.tr("alarm-keywords", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.topMargin: Theme.s2
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("alarm-keywords-hint", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Repeater {
        model: root.alarm.keywords
        delegate: RowLayout {
            required property int index
            required property var modelData
            Layout.fillWidth: true
            Txt {
                text: modelData.text + (modelData.wholeWord ? " · " + App.tr("alarm-whole-word", App.revision) : "")
                Layout.fillWidth: true
            }
            IconButton {
                glyph: "x"
                tip: App.tr("alarm-remove", App.revision)
                onClicked: Focus.removeKeyword(index)
            }
        }
    }
    RowLayout {
        spacing: Theme.s2
        Layout.fillWidth: true
        InputField {
            id: keyword
            Layout.fillWidth: true
            maximumLength: 64
            placeholderText: App.tr("alarm-keyword-placeholder", App.revision)
            Accessible.name: App.tr("alarm-keywords", App.revision)
            Keys.onReturnPressed: root.addKeyword()
            Keys.onEnterPressed: root.addKeyword()
        }
        AppButton {
            text: App.tr("alarm-keyword-add", App.revision)
            enabled: keyword.text.trim() !== ""
            onClicked: root.addKeyword()
        }
    }
    SwitchRow {
        id: whole
        Layout.fillWidth: true
        property bool wholeWord: false
        label: App.tr("alarm-whole-word-option", App.revision)
        value: wholeWord
        onToggledTo: on => wholeWord = on
    }

    AppButton {
        text: App.tr("alarm-test", App.revision)
        onClicked: Focus.testAlarm()
    }
}
