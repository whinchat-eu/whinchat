import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// First steps: pick the service (Microsoft Teams, Nextcloud Talk, ...), then the kind of
// account (Teams: work or personal, with a device code as an option) or the server
// address (Nextcloud Talk) or the server, user name and password (Matrix). `picked` carries
// everything App.beginSignIn needs, `passwordPicked` what App.beginPasswordSignIn needs and
// `stepwisePicked` the backend for App.beginStepwiseSignIn (Telegram; marked experimental).
ColumnLayout {
    id: root
    signal picked(string backend, string kind, bool browser, string server)
    signal passwordPicked(string backend, string server, string user, string password)
    signal stepwisePicked(string backend)
    signal ssoPicked(string backend, string server, string provider)

    readonly property var backends: Util.parse(App.backendsJson)
    property string chosen: ""
    readonly property var current: backends.find(b => b.id === chosen) || null

    // Pick the only service at once; with several, the person chooses.
    function reset() {
        chosen = backends.length === 1 ? backends[0].id : ""
    }
    function choose(id) {
        chosen = id
        const b = current
        if (b && b.stepwise === true) {
            stepwisePicked(b.id)
            return
        }
        if (b && !b.needsServer && b.kinds.length === 0)
            picked(b.id, "", true, "")
    }
    // A backend without its own text is shown by its id.
    function backendName(id) {
        const t = App.tr("backend-" + id, App.revision)
        return t === "backend-" + id ? id : t
    }
    function submitServer() {
        if (server.text.trim() !== "")
            picked(chosen, "", true, server.text.trim())
    }
    onBackendsChanged: reset()
    Component.onCompleted: reset()

    spacing: Theme.s3

    component ChooseCard: Button {
        id: card
        property string glyph
        property string title
        property string hint
        // Shown next to the title, for a service that is not yet tried against the real thing.
        property bool experimental: false

        Layout.fillWidth: true
        implicitHeight: Theme.px(76)
        hoverEnabled: true
        focusPolicy: Qt.StrongFocus
        Keys.onReturnPressed: clicked()
        Keys.onEnterPressed: clicked()
        Accessible.name: title + ". " + (experimental ? App.tr("backend-experimental", App.revision) + ". " : "") + hint
        background: Rectangle {
            radius: Theme.radiusL
            color: card.down ? Theme.press : card.hovered ? Theme.hover : Theme.card
            border.width: card.visualFocus ? 3 : 1
            border.color: card.visualFocus ? Theme.focus : Theme.outline
        }
        contentItem: RowLayout {
            spacing: Theme.s4
            Avatar {
                glyph: card.glyph
                name: card.title
                size: Theme.px(44)
                Layout.leftMargin: Theme.s2
            }
            ColumnLayout {
                spacing: 2
                Layout.fillWidth: true
                RowLayout {
                    spacing: Theme.s2
                    Layout.fillWidth: true
                    Txt {
                        text: card.title
                        font.bold: true
                        font.pixelSize: Theme.fontLarge
                    }
                    Rectangle {
                        visible: card.experimental
                        radius: height / 2
                        color: "transparent"
                        border.width: 1
                        border.color: Theme.muted
                        implicitWidth: tag.implicitWidth + 2 * Theme.s2
                        implicitHeight: tag.implicitHeight + Theme.s1
                        Txt {
                            id: tag
                            anchors.centerIn: parent
                            text: App.tr("backend-experimental", App.revision)
                            color: Theme.muted
                            font.pixelSize: Theme.fontSmall
                        }
                    }
                    Item { Layout.fillWidth: true }
                }
                Txt {
                    text: card.hint
                    color: Theme.muted
                    Layout.fillWidth: true
                }
            }
            Icon {
                name: "caret-left"
                rotation: 180
                color: Theme.muted
                Layout.rightMargin: Theme.s2
            }
        }
    }

    // 1. the service
    Repeater {
        model: root.current === null ? root.backends : []
        delegate: ChooseCard {
            required property var modelData
            glyph: modelData.id === "corp" ? "users-three" : "chat-circle-dots"
            title: root.backendName(modelData.id)
            hint: App.tr("backend-" + modelData.id + "-hint", App.revision)
            experimental: modelData.experimental === true
            onClicked: root.choose(modelData.id)
        }
    }
    // 2a. the kind of account (Teams)
    ChooseCard {
        visible: root.current !== null && !root.current.needsServer && root.current.kinds.indexOf("personal") >= 0
        onClicked: root.picked(root.chosen, "personal", !deviceBox.checked, "")
        glyph: "house"
        title: App.tr("sign-in-kind-personal", App.revision)
        hint: App.tr("sign-in-kind-personal-hint", App.revision)
    }
    ChooseCard {
        visible: root.current !== null && !root.current.needsServer && root.current.kinds.indexOf("work") >= 0
        onClicked: root.picked(root.chosen, "work", !deviceBox.checked, "")
        glyph: "briefcase"
        title: App.tr("sign-in-kind-work", App.revision)
        hint: App.tr("sign-in-kind-work-hint", App.revision)
    }
    CheckBox {
        id: deviceBox
        visible: root.current !== null && !root.current.needsServer && root.current.kinds.length > 0
        text: App.tr("sign-in-use-device-code", App.revision)
        Layout.topMargin: Theme.s2
        indicator: Rectangle {
            x: 0
            y: (parent.height - height) / 2
            width: Theme.px(22)
            height: Theme.px(22)
            radius: 5
            color: Theme.card
            border.width: deviceBox.visualFocus ? 3 : 2
            border.color: deviceBox.visualFocus ? Theme.focus : Theme.text
            Icon {
                visible: deviceBox.checked
                anchors.centerIn: parent
                name: "check"
                size: Theme.px(16)
            }
        }
        contentItem: Txt {
            text: deviceBox.text
            leftPadding: 22 + Theme.s2
            verticalAlignment: Text.AlignVCenter
        }
    }
    // 2c. the server, user name and password (Matrix)
    SignInPassword {
        visible: root.current !== null && root.current.needsPassword === true
        backend: root.chosen
        Layout.fillWidth: true
        onSubmitted: (server, user, password) => root.passwordPicked(root.chosen, server, user, password)
        onSsoPicked: (server, provider) => root.ssoPicked(root.chosen, server, provider)
    }
    // 2b. the server address (Nextcloud Talk)
    ColumnLayout {
        visible: root.current !== null && root.current.needsServer && root.current.needsPassword !== true
        spacing: Theme.s2
        Layout.fillWidth: true
        Txt {
            text: App.tr("sign-in-server-label", App.revision)
            font.bold: true
            Layout.fillWidth: true
        }
        InputField {
            id: server
            glyph: "link"
            placeholderText: App.tr("sign-in-server-placeholder", App.revision)
            Accessible.name: App.tr("sign-in-server-label", App.revision)
            inputMethodHints: Qt.ImhUrlCharactersOnly | Qt.ImhNoPredictiveText
            Layout.fillWidth: true
            onAccepted: root.submitServer()
        }
        Txt {
            text: App.tr("sign-in-server-hint", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
        AppButton {
            kind: "primary"
            text: App.tr("sign-in-continue", App.revision)
            enabled: server.text.trim() !== ""
            Layout.topMargin: Theme.s2
            onClicked: root.submitServer()
        }
    }
    AppButton {
        visible: root.current !== null && root.backends.length > 1
        kind: "ghost"
        glyph: "caret-left"
        text: App.tr("sign-in-other-service", App.revision)
        Layout.alignment: Qt.AlignHCenter
        onClicked: root.chosen = ""
    }
}
