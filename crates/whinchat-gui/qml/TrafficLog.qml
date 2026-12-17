import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The connections of the last 24 hours, newest first: when, where to, what for, which
// kind of data, how much. Never the content.
ColumnLayout {
    id: root
    spacing: Theme.s3

    RowLayout {
        Layout.fillWidth: true
        spacing: Theme.s3
        Txt {
            text: App.tr("settings-page-connections", App.revision)
            font.bold: true
            font.pixelSize: Theme.fontLarge
            Layout.fillWidth: true
            Accessible.role: Accessible.Heading
        }
        AppButton {
            text: App.tr("traffic-clear", App.revision)
            enabled: list.count > 0
            onClicked: App.clearTrafficLog()
        }
    }
    Txt {
        text: App.tr("traffic-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    ListView {
        id: list
        Layout.fillWidth: true
        Layout.fillHeight: true
        clip: true
        model: TrafficModel
        spacing: Theme.s2
        boundsBehavior: Flickable.StopAtBounds
        activeFocusOnTab: true
        Accessible.role: Accessible.List
        Accessible.name: App.tr("settings-page-connections", App.revision)
        ScrollBar.vertical: AppScrollBar {}
        delegate: Rectangle {
            id: entry
            required property int seq
            required property double timeMs
            required property string host
            required property string feature
            required property string category
            required property double bytesOut
            required property double bytesIn
            required property string accountId
            required property string accountLabel
            required property string accountColor
            width: ListView.view.width - Theme.s3
            height: content.implicitHeight + 2 * Theme.s2
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
            Accessible.role: Accessible.ListItem
            Accessible.name: Util.dayTime(timeMs) + ", " + host + ", " + feat.text + ", " + cat.text
                + ", " + App.tr("traffic-sent", App.revision) + " " + Util.bytesText(bytesOut)
                + ", " + App.tr("traffic-received", App.revision) + " " + Util.bytesText(bytesIn)

            ColumnLayout {
                id: content
                anchors.fill: parent
                anchors.margins: Theme.s2
                anchors.leftMargin: Theme.s3
                anchors.rightMargin: Theme.s3
                spacing: 2
                RowLayout {
                    spacing: Theme.s2
                    Layout.fillWidth: true
                    AccountDot {
                        accountColor: entry.accountColor
                        label: entry.accountLabel
                        abbr: ""
                        size: Theme.px(12)
                    }
                    Txt {
                        text: entry.host
                        font.bold: true
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                    Txt {
                        text: Util.dayTime(entry.timeMs)
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                    }
                }
                RowLayout {
                    spacing: Theme.s2
                    Layout.fillWidth: true
                    FeatureLabel { id: feat; feature: entry.feature; font.pixelSize: Theme.fontSmall }
                    Txt { text: "·"; color: Theme.muted; font.pixelSize: Theme.fontSmall }
                    CategoryList { id: cat; categories: entry.category; color: Theme.muted; font.pixelSize: Theme.fontSmall; Layout.fillWidth: true }
                    Txt {
                        text: "↑ " + Util.bytesText(entry.bytesOut) + "  ↓ " + Util.bytesText(entry.bytesIn)
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        wrapMode: Text.NoWrap
                        Accessible.ignored: true
                    }
                }
            }
        }
    }
    EmptyState {
        visible: list.count === 0
        Layout.fillWidth: true
        glyph: "wifi-slash"
        title: App.tr("traffic-empty", App.revision)
    }
}
