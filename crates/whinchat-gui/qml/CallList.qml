import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "CallUtil.js" as CallUtil

// The calls: the ones that ring (also those the rules for notifications held back, which rang
// without a window or a sound), the ones that run, and the log of the calls that are over, newest
// first, with the missed ones lit until they were seen. A row calls back (voice, or video where the
// account can), and "Mark as seen" clears the lit rows. The log lives in memory only: it is gone
// when the program ends, and it holds no name while the lock screen is on.
AppDialog {
    id: root
    readonly property var calls: Util.parse(Calls.callsJson)
    readonly property var log: Util.parse(Calls.logJson)
    // Calls of services this program cannot take part in: information only.
    readonly property var allNotices: Util.parse(Calls.noticesJson)
    readonly property var notices: allNotices.filter(n => filter === "" || n.account === filter)
    readonly property var accounts: Util.parseObject(Calls.accountsJson) || ({})
    readonly property var capsAll: Util.parseObject(Messaging.capsJson) || ({})
    readonly property var rules: Util.parseObject(Calls.rulesJson) || ({})
    // "" shows every account.
    property string filter: ""
    // The calls that were missed and not seen when the list opened: they stay lit while it is open.
    property var fresh: ({})
    readonly property var ringing: calls.filter(c => c.state === "ringing" && (filter === "" || c.account === filter))
    readonly property var running: calls.filter(c => c.state !== "ringing" && (filter === "" || c.account === filter))
    readonly property var entries: log.filter(e => filter === "" || e.account === filter)
    readonly property var accountIds: {
        const ids = []
        for (const e of log.concat(calls, allNotices))
            if (ids.indexOf(e.account) < 0)
                ids.push(e.account)
        return ids
    }
    readonly property alias list: view
    signal showRequested(string accountId, string callId)

    title: App.tr("call-list-title", App.revision)
    preferredWidth: Theme.px(660)

    function show() {
        const f = {}
        for (const e of log)
            if (e.outcome === "missed" && !e.seen)
                f[e.account + "|" + e.call] = true
        fresh = f
        open()
    }
    onClosed: Calls.markSeen("")
    function isFresh(e) {
        return fresh[e.account + "|" + e.call] === true
    }
    function canCall(account, kind) {
        const caps = capsAll[account] || ({})
        if (rules.callsAllowed === false)
            return false
        return kind === "video" ? caps.callVideo === true && rules.videoAllowed !== false : caps.callAudio === true
    }
    function reasonText(e) {
        // The network rule that stopped the call is the more exact reason.
        if (e.netBlock)
            return App.tr(e.netBlock, App.revision)
        return e.outcome === "missed" ? App.tr("call-end-missed", App.revision)
            : e.reason !== "hangup" && e.reason !== "declined" ? App.tr("call-end-" + e.reason, App.revision) : ""
    }
    function summary(e) {
        const parts = [App.tr(e.kind === "video" ? "call-kind-video" : "call-kind-audio", App.revision),
            App.tr(e.direction === "incoming" ? "call-direction-incoming" : "call-direction-outgoing", App.revision)]
        if (e.startedMs > 0)
            parts.push(Util.dateTime(e.startedMs))
        if (e.durationMs > 0)
            parts.push(CallUtil.clock(e.durationMs))
        return parts.join(" · ")
    }

    Txt {
        text: App.tr("call-list-hint", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }
    // One account or all.
    Flow {
        visible: root.accountIds.length > 1
        Layout.fillWidth: true
        spacing: Theme.s1
        Accessible.role: Accessible.Grouping
        Accessible.name: App.tr("call-list-accounts", App.revision)
        ChoiceButton {
            label: App.tr("call-list-all-accounts", App.revision)
            on: root.filter === ""
            onClicked: root.filter = ""
        }
        Repeater {
            model: root.accountIds
            delegate: ChoiceButton {
                required property string modelData
                label: root.accounts[modelData] ? root.accounts[modelData].name : modelData
                on: root.filter === modelData
                onClicked: root.filter = modelData
            }
        }
    }
    RowLayout {
        Layout.fillWidth: true
        Item { Layout.fillWidth: true }
        AppButton {
            objectName: "markAllSeen"
            text: App.tr("call-mark-seen", App.revision)
            glyph: "checks"
            enabled: Calls.missedUnseen > 0
            onClicked: {
                root.fresh = ({})
                Calls.markSeen(root.filter)
            }
        }
    }

    // What rings and what runs.
    Repeater {
        model: root.ringing.concat(root.running)
        delegate: Rectangle {
            id: live
            required property var modelData
            readonly property bool rings: modelData.state === "ringing"
            objectName: "liveCall"
            Layout.fillWidth: true
            implicitHeight: liveRow.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.width: 1
            border.color: rings ? Theme.accent : Theme.line
            Accessible.role: Accessible.Grouping
            Accessible.name: modelData.peer + ", " + App.tr("call-state-" + modelData.state, App.revision)
                + (rings && modelData.silent ? ", " + App.tr("call-held-back", App.revision) : "")
            RowLayout {
                id: liveRow
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s3
                Icon {
                    name: live.modelData.kind === "video" ? "video-camera" : "phone-call"
                    color: live.rings ? Theme.accent : Theme.text
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    Txt {
                        text: live.modelData.peer !== "" ? live.modelData.peer : App.tr("call-ring-neutral", App.revision)
                        font.bold: true
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                    }
                    Txt {
                        text: App.tr("call-state-" + live.modelData.state, App.revision)
                            + (live.rings && live.modelData.silent ? " · " + App.tr("call-held-back", App.revision) : "")
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                }
                AppButton {
                    objectName: "liveShow"
                    visible: !live.rings
                    text: App.tr("call-show", App.revision)
                    onClicked: root.showRequested(live.modelData.account, live.modelData.call)
                }
                AppButton {
                    objectName: "liveDecline"
                    visible: live.rings
                    text: App.tr("call-decline", App.revision)
                    kind: "danger"
                    onClicked: Calls.decline(live.modelData.account, live.modelData.call)
                }
                AppButton {
                    objectName: "liveAccept"
                    visible: live.rings
                    text: App.tr("call-accept", App.revision)
                    kind: "primary"
                    onClicked: Calls.accept(live.modelData.account, live.modelData.call, live.modelData.kind)
                }
            }
        }
    }

    // Calls that this program cannot take: a hint, no button to accept or decline.
    Txt {
        objectName: "noticeTitle"
        visible: root.notices.length > 0
        text: App.tr("call-notice-title", App.revision)
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.Heading
    }
    Repeater {
        model: root.notices
        delegate: Rectangle {
            id: hint
            required property var modelData
            objectName: "callNotice"
            Layout.fillWidth: true
            implicitHeight: hintRow.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.width: 1
            border.color: Theme.line
            readonly property string who: modelData.peer !== "" ? modelData.peer : App.tr("call-ring-neutral", App.revision)
            readonly property string message: App.trArgs("call-notice-" + modelData.what, JSON.stringify({ who: who }), App.revision)
            Accessible.role: Accessible.StaticText
            Accessible.name: message
            RowLayout {
                id: hintRow
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s3
                Icon {
                    name: hint.modelData.kind === "video" ? "video-camera" : "phone-call"
                    color: Theme.muted
                }
                Txt {
                    text: hint.message
                    Layout.fillWidth: true
                }
                AccountDot {
                    readonly property var info: root.accounts[hint.modelData.account]
                    visible: info !== undefined && root.accountIds.length > 1
                    accountColor: info ? info.color : Theme.muted
                    abbr: info ? info.abbr : ""
                    label: info ? info.name : ""
                    size: Theme.px(12)
                }
            }
        }
    }

    Txt {
        visible: root.entries.length === 0 && root.calls.length === 0 && root.notices.length === 0
        objectName: "callListEmpty"
        text: App.tr("call-list-empty", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
        Layout.topMargin: Theme.s3
    }
    ListView {
        id: view
        visible: root.entries.length > 0
        Layout.fillWidth: true
        Layout.preferredHeight: Math.min(contentHeight, Theme.px(380))
        clip: true
        spacing: Theme.s2
        model: root.entries
        boundsBehavior: Flickable.StopAtBounds
        ScrollBar.vertical: AppScrollBar {}
        Accessible.role: Accessible.List
        Accessible.name: App.tr("call-list-recent", App.revision)
        delegate: Rectangle {
            id: item
            required property var modelData
            readonly property bool missed: modelData.outcome === "missed"
            readonly property bool lit: root.isFresh(modelData) || (missed && !modelData.seen)
            objectName: "callLogRow"
            width: ListView.view.width
            height: line.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.width: lit ? 2 : 1
            border.color: lit ? Theme.danger : Theme.line
            Accessible.role: Accessible.ListItem
            Accessible.name: (modelData.peer !== "" ? modelData.peer : App.tr("call-ring-neutral", App.revision)) + ", "
                + (missed ? App.tr("call-end-missed", App.revision) + ", " : "") + root.summary(modelData)
            RowLayout {
                id: line
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s3
                Icon {
                    name: item.missed ? "phone-x" : item.modelData.direction === "incoming" ? "phone-incoming" : "phone-outgoing"
                    color: item.missed ? Theme.danger : Theme.muted
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    RowLayout {
                        spacing: Theme.s2
                        Layout.fillWidth: true
                        Txt {
                            text: item.modelData.peer !== "" ? item.modelData.peer : App.tr("call-ring-neutral", App.revision)
                            font.bold: item.lit
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                        }
                        AccountDot {
                            readonly property var info: root.accounts[item.modelData.account]
                            visible: info !== undefined && root.accountIds.length > 1
                            accountColor: info ? info.color : Theme.muted
                            abbr: info ? info.abbr : ""
                            label: info ? info.name : ""
                            size: Theme.px(12)
                        }
                    }
                    Txt {
                        text: root.summary(item.modelData)
                        color: Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                    Txt {
                        visible: text !== ""
                        text: root.reasonText(item.modelData)
                        color: item.missed || item.modelData.reason.indexOf("failed") === 0 || item.modelData.reason === "network" || (item.modelData.netBlock || "") !== ""
                            || item.modelData.reason === "privacy" || item.modelData.reason === "policy" ? Theme.danger : Theme.muted
                        font.pixelSize: Theme.fontSmall
                        Layout.fillWidth: true
                    }
                }
                CallButton {
                    objectName: "callBack"
                    visible: item.modelData.conversation !== "" && root.canCall(item.modelData.account, "audio")
                    glyph: "phone"
                    tip: App.tr("call-back", App.revision)
                    diameter: Theme.px(36)
                    onClicked: Calls.start(item.modelData.account, item.modelData.conversation, "audio")
                }
                CallButton {
                    objectName: "callBackVideo"
                    visible: item.modelData.conversation !== "" && root.canCall(item.modelData.account, "video")
                    glyph: "video-camera"
                    tip: App.tr("call-back-video", App.revision)
                    diameter: Theme.px(36)
                    onClicked: Calls.start(item.modelData.account, item.modelData.conversation, "video")
                }
            }
        }
    }
}
