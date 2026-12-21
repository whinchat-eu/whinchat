import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// A bookmark of a message or of a conversation, with a note and a tag. Only a reference is
// kept (which message, the title of the conversation, when it was sent) unless the person ticks
// "keep a copy": then a short excerpt and the sender's name are kept too. Local only; nothing is
// written to a service, and it is independent of what the service calls "saved" or "pinned".
AppDialog {
    id: root
    property string accountId: ""
    property string convId: ""
    // Empty: a bookmark of the conversation.
    property string messageId: ""
    property string convTitle: ""
    property string messageText: ""
    property string sender: ""
    property double sentMs: 0
    property string bookmarkId: ""
    property bool hasCopy: false
    readonly property bool forMessage: messageId !== ""
    readonly property alias noteInput: note
    readonly property alias tagInput: tag
    readonly property alias copySwitch: keepCopy
    readonly property var tags: Util.parse(Quick.tagsJson)

    title: App.tr(bookmarkId !== "" ? "bookmark-edit-title" : "bookmark-add-title", App.revision)
    preferredWidth: Theme.px(500)

    function start(account, conv, message, name, text, from, sent) {
        accountId = account
        convId = conv
        messageId = message || ""
        convTitle = name || ""
        messageText = text || ""
        sender = from || ""
        sentMs = sent || 0
        const old = Util.parseObject(Quick.bookmarkOf(account, conv, messageId))
        bookmarkId = old ? old.id : ""
        hasCopy = !!old && old.copy !== null
        note.text = old ? old.note : ""
        tag.text = old ? old.tag : ""
        keepCopy.value = hasCopy
        open()
    }
    function save() {
        const copy = forMessage && keepCopy.value
        if (bookmarkId !== "") {
            Quick.bookmarkUpdate(bookmarkId, note.text, tag.text)
            if (hasCopy && forMessage && !copy)
                Quick.bookmarkDropCopy(bookmarkId)
            else if (!hasCopy && copy && messageText !== "")
                Quick.bookmarkSave(accountId, convId, messageId, note.text, tag.text, true, messageText, sender, sentMs)
        } else {
            Quick.bookmarkSave(accountId, convId, messageId, note.text, tag.text, copy, messageText, sender, sentMs)
        }
        close()
    }
    onOpened: note.forceActiveFocus()

    Txt {
        text: root.convTitle
        font.bold: true
        elide: Text.ElideRight
        wrapMode: Text.NoWrap
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("bookmark-note", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
    }
    InputField {
        id: note
        Layout.fillWidth: true
        maximumLength: 500
        Accessible.name: App.tr("bookmark-note", App.revision)
        onAccepted: root.save()
    }
    Txt {
        text: App.tr("bookmark-tag", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
    }
    InputField {
        id: tag
        Layout.fillWidth: true
        maximumLength: 32
        Accessible.name: App.tr("bookmark-tag", App.revision)
        onAccepted: root.save()
    }
    Flow {
        visible: root.tags.length > 0
        Layout.fillWidth: true
        spacing: Theme.s2
        Repeater {
            model: root.tags
            delegate: ChoiceButton {
                required property string modelData
                label: modelData
                on: tag.text === modelData
                onClicked: tag.text = modelData
            }
        }
    }
    SwitchRow {
        id: keepCopy
        visible: root.forMessage && (root.hasCopy || root.messageText !== "")
        Layout.fillWidth: true
        label: App.tr("bookmark-keep-copy", App.revision)
        hint: App.tr("bookmark-keep-copy-hint", App.revision)
        onToggledTo: on => value = on
    }
    Txt {
        visible: root.forMessage && !keepCopy.value && !root.hasCopy
        text: App.tr("bookmark-reference-only", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.s2
        AppButton {
            text: App.tr("bookmark-save", App.revision)
            kind: "primary"
            onClicked: root.save()
        }
        AppButton {
            visible: root.bookmarkId !== ""
            text: App.tr("bookmark-remove", App.revision)
            glyph: "trash"
            onClicked: {
                Quick.bookmarkRemove(root.bookmarkId)
                root.close()
            }
        }
    }
}
