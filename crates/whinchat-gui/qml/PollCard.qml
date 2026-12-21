import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// The answers of a poll in a message: one button per option with a bar for its share of the votes,
// the count, a check on the ones the person chose, and "Close the poll" for the author. `poll` is
// the `poll` of the `convoJson` role ({question, multiple, closed, total, options: [{id, text,
// votes, mine}]}). The question is the text of the message. Voting and closing need `canVote` and
// `canClose` (the capability `polls` of the account); without them the card only shows the result.
Column {
    id: root
    property var poll: null
    property bool canVote: false
    property bool canClose: false
    property color fg: Theme.text
    property color fgMuted: Theme.muted
    property color panelColor: Theme.hover
    // The wanted width of the card.
    property real wanted: Theme.px(300)
    readonly property bool open: poll !== null && poll.closed !== true
    readonly property int total: poll && poll.total ? poll.total : 0
    // The ids of the options the person chose.
    readonly property var mine: poll ? poll.options.filter(o => o.mine === true).map(o => String(o.id)) : []
    // The person picked an answer: the full list of the ids the vote is to be (empty withdraws it).
    signal voted(var ids)
    signal closeRequested

    // The ids the vote becomes when `id` is clicked.
    function after(id) {
        const had = mine.indexOf(id) >= 0
        if (poll.multiple === true)
            return had ? mine.filter(i => i !== id) : mine.concat([id])
        return had ? [] : [id]
    }

    spacing: Theme.s1
    visible: poll !== null && poll.options !== undefined
    width: visible ? wanted : 0

    Txt {
        objectName: "pollState"
        width: parent.width
        text: root.open
            ? App.tr(root.poll && root.poll.multiple === true ? "poll-hint-multiple" : "poll-hint-single", App.revision)
            : App.tr("poll-closed", App.revision)
        color: root.fgMuted
        font.pixelSize: Theme.fontSmall
        wrapMode: Text.WordWrap
    }

    Repeater {
        model: root.poll && root.poll.options ? root.poll.options : []
        delegate: Button {
            id: opt
            required property var modelData
            readonly property bool mine: modelData.mine === true
            readonly property int votes: modelData.votes || 0
            readonly property real share: root.total > 0 ? votes / root.total : 0
            objectName: "pollOption"
            width: root.width
            hoverEnabled: true
            focusPolicy: Qt.StrongFocus   // the keyboard votes here: Tab, then Space
            enabled: root.canVote && root.open
            implicitHeight: Math.max(Theme.touchMin, label.implicitHeight + 2 * Theme.s2)
            onClicked: root.voted(root.after(String(modelData.id)))
            Keys.onReturnPressed: if (enabled) clicked()
            Accessible.role: Accessible.CheckBox
            Accessible.checkable: true
            Accessible.checked: mine
            Accessible.name: modelData.text + ", " + App.trArgs("poll-votes", JSON.stringify({ n: votes }), App.revision)
            background: Rectangle {
                radius: Theme.radiusM
                color: root.panelColor
                border.width: opt.visualFocus ? 3 : opt.mine ? 2 : 1
                border.color: opt.visualFocus ? Theme.focus : opt.mine ? root.fg : Theme.line
                clip: true
                Rectangle {
                    objectName: "pollBar"
                    width: parent.width * opt.share
                    height: parent.height
                    radius: parent.radius
                    color: root.fg
                    opacity: 0.18
                }
            }
            contentItem: Row {
                spacing: Theme.s2
                leftPadding: Theme.s2
                rightPadding: Theme.s2
                Icon {
                    name: "check-circle-fill"
                    visible: opt.mine
                    size: Theme.px(16)
                    color: root.fg
                    anchors.verticalCenter: parent.verticalCenter
                }
                Txt {
                    id: label
                    width: opt.width - 2 * Theme.s2 - countText.implicitWidth - Theme.s2 - (opt.mine ? Theme.px(16) + Theme.s2 : 0)
                    text: opt.modelData.text
                    color: root.fg
                    font.bold: opt.mine
                    wrapMode: Text.Wrap
                    anchors.verticalCenter: parent.verticalCenter
                }
                Txt {
                    id: countText
                    objectName: "pollCount"
                    text: String(opt.votes)
                    color: root.fg
                    wrapMode: Text.NoWrap
                    anchors.verticalCenter: parent.verticalCenter
                }
            }
        }
    }

    Row {
        width: parent.width
        spacing: Theme.s2
        Txt {
            objectName: "pollTotal"
            text: App.trArgs("poll-votes", JSON.stringify({ n: root.total }), App.revision)
            color: root.fgMuted
            font.pixelSize: Theme.fontSmall
            wrapMode: Text.NoWrap
            anchors.verticalCenter: parent.verticalCenter
        }
        Button {
            objectName: "pollClose"
            visible: root.canClose && root.open
            focusPolicy: Qt.StrongFocus
            hoverEnabled: true
            implicitHeight: Theme.touchMin
            implicitWidth: closeText.implicitWidth + 2 * Theme.s2
            onClicked: root.closeRequested()
            Keys.onReturnPressed: clicked()
            Accessible.role: Accessible.Button
            Accessible.name: closeText.text
            background: Rectangle {
                radius: height / 2
                color: root.panelColor
                border.width: parent.visualFocus ? 3 : 1
                border.color: parent.visualFocus ? Theme.focus : Theme.line
            }
            contentItem: Txt {
                id: closeText
                text: App.tr("poll-close", App.revision)
                color: root.fg
                font.pixelSize: Theme.fontSmall
                wrapMode: Text.NoWrap
                horizontalAlignment: Text.AlignHCenter
                verticalAlignment: Text.AlignVCenter
            }
        }
    }
}
