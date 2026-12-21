import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// Asks for a poll: a question, two to ten answers and whether several may be picked. The caller
// shows it only for an account with the capability `polls`; `Convo.pollCreate` sends it.
AppDialog {
    id: root
    objectName: "pollDialog"
    property string accountId
    property string convId
    readonly property int maxOptions: 10
    readonly property alias questionField: question
    // The answers as typed (empty ones included).
    property var answers: ["", ""]
    readonly property string questionText: question.text.trim()
    readonly property var filled: answers.map(a => a.trim()).filter(a => a !== "")
    readonly property bool valid: questionText !== "" && filled.length >= 2 && filled.length <= maxOptions
        && new Set(filled).size === filled.length
    readonly property bool duplicates: new Set(filled).size !== filled.length

    title: App.tr("poll-create", App.revision)

    function ask(account, conv) {
        accountId = account
        convId = conv
        open()
    }
    function setAnswer(i, text) {
        const next = answers.slice()
        next[i] = text
        answers = next
    }
    function submit() {
        if (!valid)
            return
        Convo.pollCreate(accountId, convId, questionText, JSON.stringify(filled), multi.value)
        close()
    }

    onAboutToShow: {
        question.text = ""
        answers = ["", ""]
        multi.value = false
    }
    onOpened: question.forceActiveFocus()

    Txt {
        text: App.tr("poll-question", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    InputField {
        id: question
        objectName: "pollQuestion"
        maximumLength: 300
        Accessible.name: App.tr("poll-question", App.revision)
        Layout.fillWidth: true
    }
    Repeater {
        model: root.answers.length
        delegate: RowLayout {
            id: line
            required property int index
            Layout.fillWidth: true
            spacing: Theme.s2
            InputField {
                objectName: "pollAnswer"
                text: root.answers[line.index] !== undefined ? root.answers[line.index] : ""
                maximumLength: 300
                placeholderText: App.trArgs("poll-option-n", JSON.stringify({ n: line.index + 1 }), App.revision)
                Accessible.name: placeholderText
                Layout.fillWidth: true
                onTextEdited: root.setAnswer(line.index, text)
            }
            IconButton {
                objectName: "pollRemove"
                visible: root.answers.length > 2
                glyph: "trash"
                tip: App.trArgs("poll-remove-option", JSON.stringify({ n: line.index + 1 }), App.revision)
                onClicked: root.answers = root.answers.filter((a, i) => i !== line.index)
            }
        }
    }
    AppButton {
        objectName: "pollAdd"
        kind: "ghost"
        visible: root.answers.length < root.maxOptions
        text: App.tr("poll-add-option", App.revision)
        onClicked: root.answers = root.answers.concat([""])
    }
    Txt {
        objectName: "pollDuplicates"
        visible: root.duplicates
        text: App.tr("poll-duplicates", App.revision)
        color: Theme.danger
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    SwitchRow {
        id: multi
        objectName: "pollMultiple"
        Layout.fillWidth: true
        label: App.tr("poll-multiple", App.revision)
        hint: App.tr("poll-multiple-hint", App.revision)
        onToggledTo: on => value = on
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
            objectName: "pollSubmit"
            kind: "primary"
            text: App.tr("poll-submit", App.revision)
            enabled: root.valid
            onClicked: root.submit()
        }
    }
}
