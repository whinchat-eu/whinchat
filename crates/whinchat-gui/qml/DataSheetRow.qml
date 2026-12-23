import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// One feature of the data sheet: what it is for, which servers it talks to, which kinds
// of data go there, whether a third party is involved, and the switch for optional ones.
Rectangle {
    id: root
    required property var model     // `enabled` is an Item property, so read every role from here
    readonly property string feature: model.feature
    readonly property string hosts: model.hosts
    readonly property string categories: model.categories
    readonly property bool thirdParty: model.thirdParty
    readonly property bool optional: model.optional
    readonly property string note: model.note || ""   // replaces the general hint ("" = none)
    property string accountId

    implicitHeight: col.implicitHeight + 2 * Theme.s3
    radius: Theme.radiusM
    color: Theme.card
    border.color: Theme.line
    Accessible.role: Accessible.ListItem
    Accessible.name: feat.text + ", " + hosts + ", " + cats.text + (thirdParty ? ", " + App.tr("sheet-third-party", App.revision) : "")

    ColumnLayout {
        id: col
        anchors.fill: parent
        anchors.margins: Theme.s3
        spacing: Theme.s2
        RowLayout {
            spacing: Theme.s2
            Layout.fillWidth: true
            FeatureLabel {
                id: feat
                feature: root.feature
                font.bold: true
                font.pixelSize: Theme.fontLarge
                Layout.fillWidth: true
            }
            // Never colour alone: the tag has an icon and a word.
            Rectangle {
                visible: root.thirdParty
                radius: Theme.radiusS
                color: Theme.warnBg
                implicitWidth: tag.implicitWidth + 2 * Theme.s2 + 20
                implicitHeight: tag.implicitHeight + Theme.s1
                Row {
                    anchors.centerIn: parent
                    spacing: Theme.s1
                    Icon { name: "warning-circle"; size: 16; color: Theme.warn; anchors.verticalCenter: parent.verticalCenter }
                    Txt {
                        id: tag
                        text: App.tr("sheet-third-party", App.revision)
                        color: Theme.warn
                        font.bold: true
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                    }
                }
            }
        }
        GridLayout {
            columns: 2
            columnSpacing: Theme.s3
            rowSpacing: Theme.s1
            Layout.fillWidth: true
            Txt { text: App.tr("sheet-hosts", App.revision); color: Theme.muted; Layout.preferredWidth: 110; Layout.alignment: Qt.AlignTop }
            Txt { text: root.hosts === "*" ? App.tr("sheet-hosts-any", App.revision) : root.hosts; Layout.fillWidth: true }
            Txt { text: App.tr("sheet-categories", App.revision); color: Theme.muted; Layout.preferredWidth: 110; Layout.alignment: Qt.AlignTop }
            CategoryList { id: cats; categories: root.categories; Layout.fillWidth: true }
        }
        // A feature may say more (`sheet-note-<feature>`), such as who sees which address.
        Txt {
            readonly property string noteKey: "sheet-note-" + root.feature
            readonly property string note: App.tr(noteKey, App.revision)
            visible: note !== noteKey
            text: note
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        SwitchRow {
            visible: root.optional
            Layout.fillWidth: true
            label: App.tr("sheet-optional", App.revision)
            hint: root.note !== "" ? App.tr(root.note, App.revision) : App.tr("sheet-optional-hint", App.revision)
            value: root.model.enabled
            onToggledTo: on => App.setFeatureEnabled(root.accountId, root.feature, on)
        }
        Txt {
            visible: !root.optional
            text: App.tr("sheet-required", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
    }
}
