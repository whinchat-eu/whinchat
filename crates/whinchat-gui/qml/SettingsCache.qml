import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The message cache: how long each account's messages stay on this computer (encrypted, key in
// the system keyring), what it takes, and the buttons to clear it.
Item {
    id: root
    readonly property var cache: Util.parseObject(App.cacheJson) || ({})
    readonly property bool available: cache.available === true
    readonly property var accounts: cache.accounts || []
    readonly property bool keyringMissing: accounts.some(a => a.state === "no-keyring")
    readonly property bool altered: accounts.some(a => a.state === "altered" || a.state === "rolled-back")

    function info(id) {
        return accounts.find(a => a.accountId === id) || null
    }
    function closePopups() {
        clearAll.close()
        rotate.close()
    }
    onVisibleChanged: if (visible) App.refreshCache()
    Component.onCompleted: App.refreshCache()

    ConfirmDialog {
        id: clearAll
        title: App.tr("cache-clear-all-title", App.revision)
        message: App.tr("cache-clear-all-text", App.revision)
        confirmText: App.tr("cache-clear-all", App.revision)
        danger: true
        onConfirmed: App.clearAllCaches()
    }

    ConfirmDialog {
        id: rotate
        title: App.tr("cache-rotate-title", App.revision)
        message: App.tr("cache-rotate-text", App.revision)
        confirmText: App.tr("cache-rotate", App.revision)
        onConfirmed: App.rotateLocalKeys()
    }

    SettingsPage {
        anchors.fill: parent
        title: App.tr("settings-page-cache", App.revision)

        Txt {
            text: App.tr("cache-intro", App.revision)
            color: Theme.muted
            Layout.fillWidth: true
        }
        Txt {
            visible: !root.available
            text: App.tr("cache-unavailable", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        Txt {
            visible: root.available && root.keyringMissing
            text: App.tr("cache-disabled-hint", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        Txt {
            visible: root.available && root.altered
            text: App.tr("cache-altered-hint", App.revision)
            color: Theme.warn
            font.bold: true
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        Txt {
            visible: root.available
            text: root.cache.building === true
                ? App.tr("cache-index-building", App.revision)
                : App.trArgs("cache-index", JSON.stringify({ n: root.cache.indexed || 0 }), App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        Repeater {
            model: root.available ? AccountsModel : null
            delegate: Rectangle {
                id: card
                required property var model
                readonly property var stats: root.info(model.accountId)
                Layout.fillWidth: true
                implicitHeight: col.implicitHeight + 2 * Theme.s3
                radius: Theme.radiusM
                color: Theme.card
                border.color: Theme.line

                ColumnLayout {
                    id: col
                    anchors.fill: parent
                    anchors.margins: Theme.s3
                    spacing: Theme.s2
                    RowLayout {
                        spacing: Theme.s2
                        Layout.fillWidth: true
                        AccountDot {
                            accountColor: card.model.color
                            abbr: card.model.abbr
                            label: card.model.label
                            size: Theme.px(24)
                            showAbbr: true
                        }
                        Txt {
                            text: card.model.label
                            font.bold: true
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                        }
                    }
                    ChoiceRow {
                        Layout.fillWidth: true
                        title: App.tr("cache-retention", App.revision)
                        current: card.stats ? card.stats.retention : "30d"
                        choices: (root.cache.retentions || ["off", "1h", "1d", "7d", "30d", "90d", "1y", "forever"]).map(v => ({ value: v, label: App.tr("cache-retention-" + v, App.revision) }))
                        onPicked: v => App.setCacheRetention(card.model.accountId, v)
                    }
                    Txt {
                        objectName: "retentionLimit"
                        visible: (root.cache.retentions || []).length > 0 && root.cache.retentions.length < 8
                        text: App.tr("cache-policy-limit", App.revision)
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                    Txt {
                        text: App.tr("cache-retention-hint", App.revision)
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                    Txt {
                        // What the period means: removed from the disk, not only hidden.
                        readonly property string period: card.stats ? card.stats.retention : "30d"
                        visible: period !== "off" && period !== "forever"
                        text: App.trArgs("cache-retention-statement", JSON.stringify({ period: App.tr("cache-retention-" + period, App.revision) }), App.revision)
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                    Txt {
                        readonly property string state: card.stats ? card.stats.state : "ok"
                        text: state === "ok" || state === "off"
                            ? App.trArgs("cache-size", JSON.stringify({ size: Util.bytesText(card.stats ? card.stats.bytes : 0), n: card.stats ? card.stats.messages : 0 }), App.revision)
                              + (state === "off" ? " · " + App.tr("cache-state-off", App.revision) : "")
                            : App.tr("cache-state-" + state, App.revision)
                        color: state === "ok" || state === "off" ? Theme.muted : Theme.warn
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                        Accessible.role: Accessible.StaticText
                    }
                    AppButton {
                        text: App.tr("cache-clear-account", App.revision)
                        Accessible.name: App.trArgs("cache-clear-account-named", JSON.stringify({ account: card.model.label }), App.revision)
                        enabled: card.stats !== null && (card.stats.bytes > 0 || card.stats.messages > 0)
                        onClicked: App.clearCache(card.model.accountId)
                    }
                }
            }
        }
        AppButton {
            visible: root.available
            text: App.tr("cache-clear-all", App.revision)
            onClicked: clearAll.open()
        }
        Txt {
            visible: root.available
            text: App.tr("cache-rotate-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        AppButton {
            visible: root.available
            text: App.tr("cache-rotate", App.revision)
            enabled: root.cache.rotation !== "running"
            onClicked: rotate.open()
        }
        Txt {
            readonly property string rotState: root.cache.rotation || "none"
            visible: root.available && rotState !== "none"
            text: App.tr("cache-rotate-state-" + rotState, App.revision)
            color: rotState === "failed" ? Theme.warn : Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
            Accessible.role: rotState === "failed" ? Accessible.AlertMessage : Accessible.StaticText
        }
    }
}
