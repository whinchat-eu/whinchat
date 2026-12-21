import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "PanicKeys.js" as PanicKeys

// The tracker remover: the two switches and the list of parameter names it takes out of links.
ColumnLayout {
    id: root
    readonly property var view: Util.parseObject(Privacy.viewJson) || ({})
    readonly property var names: view.trackerParams || []

    spacing: Theme.s3
    function save(list) {
        Privacy.setTrackerParams(JSON.stringify(list))
    }
    function addName() {
        const p = PanicKeys.patternOf(field.text)
        if (p === "" || names.indexOf(p) >= 0 || names.length >= 200) {
            field.invalid = true
            return
        }
        field.invalid = false
        save(names.concat([p]))
        field.clear()
    }

    Txt {
        text: App.tr("tracker-heading", App.revision)
        font.bold: true
        font.pixelSize: Theme.fontLarge
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        Accessible.role: Accessible.Heading
    }
    Txt {
        text: App.tr("tracker-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("tracker-strip", App.revision)
        hint: App.tr("tracker-strip-hint", App.revision)
        value: root.view.stripTracking === true
        onToggledTo: on => Privacy.setFlag("stripTracking", on)
    }
    SwitchRow {
        Layout.fillWidth: true
        label: App.tr("tracker-display", App.revision)
        hint: App.tr("tracker-display-hint", App.revision)
        value: root.view.stripDisplay === true
        onToggledTo: on => Privacy.setFlag("stripDisplay", on)
    }
    Txt {
        text: App.tr("tracker-list", App.revision)
        font.bold: true
        Layout.fillWidth: true
    }
    Txt {
        text: App.tr("tracker-list-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    Flow {
        spacing: Theme.s2
        Layout.fillWidth: true
        Repeater {
            model: root.names
            delegate: Rectangle {
                id: chip
                required property string modelData
                height: Theme.control
                width: label.implicitWidth + remove.width + Theme.s3
                radius: Theme.radiusM
                color: Theme.card
                border.color: Theme.line
                Txt {
                    id: label
                    text: chip.modelData
                    font.family: "monospace"
                    wrapMode: Text.NoWrap
                    anchors.left: parent.left
                    anchors.leftMargin: Theme.s2
                    anchors.verticalCenter: parent.verticalCenter
                }
                IconButton {
                    id: remove
                    glyph: "x"
                    tip: App.trArgs("tracker-remove", JSON.stringify({ name: chip.modelData }), App.revision)
                    width: Theme.control - Theme.s2
                    height: width
                    anchors.right: parent.right
                    anchors.verticalCenter: parent.verticalCenter
                    onClicked: root.save(root.names.filter(n => n !== chip.modelData))
                }
            }
        }
    }
    RowLayout {
        spacing: Theme.s2
        Layout.fillWidth: true
        InputField {
            id: field
            placeholderText: App.tr("tracker-add-placeholder", App.revision)
            Accessible.name: App.tr("tracker-add-placeholder", App.revision)
            Layout.fillWidth: true
            onAccepted: root.addName()
            onTextChanged: invalid = false
        }
        AppButton {
            text: App.tr("tracker-add", App.revision)
            onClicked: root.addName()
        }
    }
    Txt {
        visible: field.invalid
        text: App.tr("tracker-add-invalid", App.revision)
        color: Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    AppButton {
        text: App.tr("tracker-reset", App.revision)
        enabled: root.view.trackerIsDefault !== true
        onClicked: Privacy.resetTrackerParams()
    }
}
