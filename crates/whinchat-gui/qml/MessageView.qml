import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQml.Models
import eu.whinchat.app

// Header, history and composer of a conversation: the selected one (pane 0), or in the
// split view the one of the second pane (pane 1, with its own model and header data).
Rectangle {
    id: root
    property bool narrow: false
    property int pane: 0
    // The split view is on: the panes show which one is worked in, and the second can be closed.
    property bool split: false
    signal backRequested
    signal closeRequested
    signal securityRequested(string accountId, string convId, string subject)

    readonly property bool second: pane === 1
    readonly property var info: second ? Util.parseObject(App.second) : null
    readonly property string convKey: second ? (info ? info.key : "") : App.currentKey
    readonly property string accountId: second ? (info ? info.accountId : "") : App.currentAccountId
    readonly property string convId: second ? (info ? info.convId : "") : App.currentConvId
    readonly property string title: second ? (info ? info.title : "") : App.currentTitle
    readonly property string accountName: second ? (info ? info.accountName : "") : App.currentAccountName
    readonly property string accountColor: second ? (info ? info.accountColor : "") : App.currentAccountColor
    readonly property string accountAbbr: second ? (info ? info.accountAbbr : "") : App.currentAccountAbbr
    readonly property string accountState: second ? (info ? info.accountState : "") : App.currentAccountState
    readonly property string level: second ? (info ? info.level : "unknown") : App.currentLevel
    readonly property bool linkPreviews: second ? (info ? info.capLinkPreviews : false) : App.currentCapLinkPreviews
    readonly property bool hasConversation: convKey !== ""
    // The account is not connected: the history comes from the encrypted local cache.
    readonly property bool offline: hasConversation && accountState !== "" && accountState !== "connected"
    // The message a search hit opened is marked for a moment.
    property string highlightId: ""
    readonly property bool worked: split && App.focusedPane === pane
    readonly property var msgModel: second ? SecondMessagesModel : MessagesModel
    // Counted from the model's own signals: ListView.count does not announce a change that
    // evens out within one event (all rows removed, the new ones inserted).
    property int rows: 0
    // Older history can be loaded by scrolling up, and is being loaded.
    readonly property bool hasOlder: second ? (info ? info.hasOlder === true : false) : App.currentHasOlder
    readonly property bool loadingOlder: second ? (info ? info.loadingOlder === true : false) : App.currentLoadingOlder
    readonly property alias messageList: list
    readonly property alias composerItem: composer

    Component.onCompleted: rows = msgModel.rowCount()
    Connections {
        target: root.msgModel
        function onRowsInserted() { root.rows = root.msgModel.rowCount(); Qt.callLater(root.tryJump) }
        function onRowsRemoved() { root.rows = root.msgModel.rowCount() }
        function onModelReset() { root.rows = root.msgModel.rowCount(); Qt.callLater(root.tryJump) }
    }

    // Scrolls to the message of a search hit (pane 0) once its row is in the model; the
    // rows of an older conversation arrive after the jump was asked for.
    function tryJump() {
        const id = App.jumpMessage
        if (second || id === "" || !hasConversation)
            return
        for (let i = 0; i < lookup.items.count; i++) {
            if (lookup.items.get(i).model.id === id) {
                highlightId = id
                list.follow = false
                list.positionViewAtIndex(i, ListView.Center)
                highlightTimer.restart()
                App.clearJump()
                return
            }
        }
    }
    Connections {
        target: App
        function onJumpMessageChanged() { Qt.callLater(root.tryJump) }
    }
    Timer {
        id: highlightTimer
        interval: 2500
        onTriggered: root.highlightId = ""
    }
    // Reaching the top (or a list too short to scroll) loads the next older chunk.
    function requestOlder() {
        if (hasOlder && !loadingOlder && hasConversation && (list.atYBeginning || list.contentHeight < list.height))
            App.loadOlder(accountId, convId)
    }
    onHasOlderChanged: Qt.callLater(requestOlder)
    onLoadingOlderChanged: if (!loadingOlder) Qt.callLater(requestOlder)

    function focusInput() {
        composer.focusInput()
    }
    function focusMessages() {
        if (list.visible)
            list.forceActiveFocus()
        else
            composer.focusInput()
    }
    // The row above `i`, for the day separator and the sender name.
    function previous(i) {
        return i > 0 && i <= lookup.items.count ? lookup.items.get(i - 1).model : null
    }

    color: Theme.canvas
    onHasConversationChanged: if (hasConversation && !narrow && (!split || worked)) focusInput()

    // Reads rows of MessagesModel by index; the view itself uses the model directly.
    DelegateModel {
        id: lookup
        model: root.msgModel
        delegate: Item {}
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        Rectangle {
            Layout.fillWidth: true
            implicitHeight: Theme.px(Theme.compact ? 56 : 68)
            color: Theme.panel
            // The pane that is worked in carries a bar in the accent colour (and the text of its name).
            Rectangle {
                visible: root.worked
                width: parent.width
                height: Theme.px(3)
                color: Theme.accent
            }
            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: Theme.s3
                anchors.rightMargin: Theme.s4
                spacing: Theme.s2
                IconButton {
                    visible: root.narrow && !root.second
                    glyph: "caret-left"
                    tip: App.tr("messages-back", App.revision)
                    onClicked: root.backRequested()
                }
                ColumnLayout {
                    visible: root.hasConversation
                    spacing: 0
                    Layout.fillWidth: true
                    Layout.leftMargin: root.narrow ? 0 : Theme.s2
                    Txt {
                        text: root.title
                        font.bold: true
                        font.pixelSize: Theme.fontLarge
                        elide: Text.ElideRight
                        wrapMode: Text.NoWrap
                        Layout.fillWidth: true
                        Accessible.role: Accessible.Heading
                    }
                    RowLayout {
                        spacing: Theme.s2
                        Layout.fillWidth: true
                        AccountDot {
                            accountColor: root.accountColor
                            abbr: root.accountAbbr
                            label: root.accountName
                            size: Theme.px(12)
                        }
                        Txt {
                            text: root.accountName + (root.accountState !== "connected"
                                ? " · " + App.tr("account-state-" + root.accountState, App.revision) : "")
                            color: Theme.muted
                            font.pixelSize: Theme.fontSmall
                            elide: Text.ElideRight
                            wrapMode: Text.NoWrap
                            Layout.fillWidth: true
                        }
                    }
                }
                SecurityIcon {
                    visible: root.hasConversation
                    level: root.level
                    showLabel: !root.narrow
                    onClicked: root.securityRequested(root.accountId, root.convId, root.title)
                }
                IconButton {
                    visible: root.second
                    glyph: "x"
                    tip: App.tr("view-split-close", App.revision)
                    onClicked: root.closeRequested()
                }
                Item {
                    visible: !root.hasConversation
                    Layout.fillWidth: true
                }
                BusyIndicator {
                    running: App.busy && !root.second && !Theme.reducedMotion
                    visible: App.busy && !root.second
                    implicitWidth: Theme.px(24)
                    implicitHeight: Theme.px(24)
                    palette.dark: Theme.accent
                    Accessible.name: App.tr("busy-label", App.revision)
                }
            }
            Rectangle {
                anchors.bottom: parent.bottom
                width: parent.width
                height: 1
                color: Theme.line
            }
        }
        ConnectionBanner {
            Layout.fillWidth: true
        }
        // Reading from the cache while the account of this conversation is not connected.
        Rectangle {
            visible: root.offline
            Layout.fillWidth: true
            implicitHeight: visible ? Math.max(Theme.control - Theme.s2, cacheRow.implicitHeight + Theme.s3) : 0
            color: Theme.warnBg
            Accessible.role: Accessible.AlertMessage
            Accessible.name: cacheNote.text
            RowLayout {
                id: cacheRow
                anchors.fill: parent
                anchors.leftMargin: Theme.s4
                anchors.rightMargin: Theme.s4
                spacing: Theme.s2
                Icon {
                    name: "wifi-slash"
                    color: Theme.warn
                    size: Theme.px(18)
                }
                Txt {
                    id: cacheNote
                    text: App.tr("cache-offline-banner", App.revision)
                    color: Theme.warn
                    Layout.fillWidth: true
                }
            }
        }
        Item {
            Layout.fillWidth: true
            Layout.fillHeight: true

            ListView {
                id: list
                property bool follow: true

                anchors.fill: parent
                visible: root.hasConversation && root.rows > 0
                clip: true
                activeFocusOnTab: true
                model: root.msgModel
                spacing: Theme.messageGap
                topMargin: Theme.s3
                bottomMargin: Theme.s3
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: AppScrollBar {}
                Accessible.role: Accessible.List
                Accessible.name: root.title
                // The keys scroll when the list has the focus (F6, Tab).
                Keys.onUpPressed: contentY = Math.max(originY - topMargin, contentY - Theme.px(60))
                Keys.onDownPressed: contentY = Math.min(originY + contentHeight + bottomMargin - height, contentY + Theme.px(60))
                Keys.onPressed: event => {
                    if (event.key === Qt.Key_PageUp) { contentY = Math.max(originY - topMargin, contentY - height * 0.9); event.accepted = true }
                    else if (event.key === Qt.Key_PageDown) { contentY = Math.min(originY + contentHeight + bottomMargin - height, contentY + height * 0.9); event.accepted = true }
                    else if (event.key === Qt.Key_Home) { contentY = originY - topMargin; event.accepted = true }
                    else if (event.key === Qt.Key_End) { follow = true; toEnd(); event.accepted = true }
                }
                // A visible ring while the list is the focus.
                Rectangle {
                    anchors.fill: parent
                    visible: list.activeFocus
                    color: "transparent"
                    border.width: 2
                    border.color: Theme.focus
                    radius: Theme.radiusS
                }

                // Older messages arrive above the first row: the row the person looks at stays where it is.
                property int keepIndex: -1
                property real keepOffset: 0
                Connections {
                    target: root.msgModel
                    function onRowsAboutToBeInserted(parent, first, last) {
                        if (first !== 0 || list.count === 0 || list.follow)
                            return
                        const i = list.indexAt(list.width / 2, list.contentY + 1)
                        const item = list.itemAtIndex(i)
                        list.keepIndex = item ? i : -1
                        list.keepOffset = item ? list.contentY - item.y : 0
                    }
                    function onRowsInserted(parent, first, last) {
                        if (first !== 0 || list.keepIndex < 0)
                            return
                        const i = list.keepIndex + (last - first + 1)
                        const offset = list.keepOffset
                        list.keepIndex = -1
                        list.positionViewAtIndex(i, ListView.Beginning)
                        list.contentY += offset
                    }
                }
                onAtYBeginningChanged: if (atYBeginning) root.requestOlder()

                // Stick to the newest message unless the user scrolled up.
                onContentYChanged: follow = atYEnd
                onContentHeightChanged: if (follow) Qt.callLater(toEnd)
                onHeightChanged: if (follow) Qt.callLater(toEnd)
                onCountChanged: if (follow) Qt.callLater(toEnd)
                // positionViewAtEnd stops short of bottomMargin, where atYEnd (and so follow) is still false.
                function toEnd() {
                    if (root.highlightId !== "")
                        return   // a search hit was opened: stay on it
                    positionViewAtEnd()
                    contentY = Math.max(originY - topMargin, originY + contentHeight + bottomMargin - height)
                }
                Connections {
                    target: root
                    function onConvKeyChanged() {
                        list.follow = true
                        Qt.callLater(list.toEnd)
                    }
                }
                delegate: MessageBubble {
                    required property int index
                    width: ListView.view.width
                    prev: root.previous(index)
                    accountId: root.accountId
                    convId: root.convId
                    linkPreviews: root.linkPreviews
                    highlighted: root.highlightId !== "" && model.id === root.highlightId
                }
            }
            // Shown while older messages come in.
            Rectangle {
                visible: root.loadingOlder
                anchors.top: parent.top
                anchors.horizontalCenter: parent.horizontalCenter
                anchors.topMargin: Theme.s2
                z: 2
                radius: height / 2
                color: Theme.card
                border.width: 1
                border.color: Theme.line
                width: olderText.implicitWidth + 2 * Theme.s3
                height: olderText.implicitHeight + Theme.s2
                Accessible.role: Accessible.StaticText
                Accessible.name: olderText.text
                Txt {
                    id: olderText
                    anchors.centerIn: parent
                    text: App.tr("messages-loading-older", App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    wrapMode: Text.NoWrap
                }
            }
            EmptyState {
                anchors.centerIn: parent
                width: Math.min(parent.width - 2 * Theme.s5, 360)
                visible: !list.visible
                bird: !root.hasConversation
                glyph: "chat-circle-dots"
                title: App.tr(root.hasConversation ? "messages-empty" : "messages-select", App.revision)
                hint: App.tr(root.hasConversation ? "messages-empty-hint" : "messages-select-hint", App.revision)
            }
        }
        Composer {
            id: composer
            Layout.fillWidth: true
            visible: root.hasConversation
            active: root.hasConversation
            offline: root.offline
            accountId: root.accountId
            convId: root.convId
            accountName: root.accountName
            accountColor: root.accountColor
            accountAbbr: root.accountAbbr
            processState: root.second ? (root.info ? root.info.processState : "") : App.currentProcessState
            processText: root.second ? (root.info ? root.info.processText : "") : App.currentProcessText
        }
    }
}
