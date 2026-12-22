import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// The setup assistant of the first start (docs/manual.md): language, look, privacy, the first account,
// notifications. It covers the window while it is `active`. Every step can be skipped, "Back"
// works, and the whole assistant can be skipped (the button, or Esc); either way the choice is
// saved (`firstStartDone`), so it is not shown again. It is run again from the settings.
// The privacy step shows the switches as they are: it turns nothing on that sends data out.
// The account step reuses the sign-in page of the window: the assistant steps aside (`waiting`)
// while that page is open and comes back when it is closed or the sign-in is done.
Rectangle {
    id: root
    objectName: "setupWizard"

    // Shown at all (the window rests behind it).
    property bool active: false
    // The sign-in page is open on behalf of the account step: the assistant is out of the way.
    property bool waiting: false
    property int step: 0
    readonly property var steps: ["welcome", "language", "look", "privacy", "account", "notify", "done"]
    readonly property string stepId: steps[step]
    readonly property int last: steps.length - 1
    // Shown: the assistant covers the window (not while the sign-in page is up for it).
    readonly property bool shown: active && !waiting
    readonly property var notifyPrefs: Util.parseObject(Notifications.prefsJson) || ({ all: { enabled: true } })
    readonly property var themeIds: ["system", "light", "dark", "high-contrast-light", "high-contrast-dark"]
    // The sign-in page was opened from here.
    signal addAccountRequested
    signal closed

    function open() {
        step = 0
        waiting = false
        active = true
        focusHeading()
    }
    function focusHeading() {
        Qt.callLater(() => { if (root.shown) heading.forceActiveFocus() })
    }
    function next() {
        if (step >= last)
            finish()
        else
            step += 1
    }
    function back() {
        if (step > 0)
            step -= 1
    }
    // Ends the assistant (finished or skipped): it is not shown again at the next start.
    function finish() {
        active = false
        waiting = false
        if (!App.firstStartDone)
            App.setUi("firstStartDone", "true")
        closed()
    }
    function addAccount() {
        waiting = true
        addAccountRequested()
    }
    // The sign-in page was left: back to the account step; after a new account on to the notifications.
    function resume(added) {
        if (!waiting)
            return
        waiting = false
        if (added)
            step = steps.indexOf("notify")
        focusHeading()
    }
    onStepChanged: focusHeading()
    onShownChanged: if (shown) focusHeading()

    visible: shown
    color: Theme.canvas
    focus: shown
    // Esc skips the assistant, like the button.
    Keys.onEscapePressed: root.finish()
    Accessible.role: Accessible.Pane
    Accessible.name: App.tr("wizard-name", App.revision)

    // The window behind does not get the mouse.
    MouseArea {
        anchors.fill: parent
        hoverEnabled: true
        acceptedButtons: Qt.AllButtons
        onWheel: wheel => wheel.accepted = true
    }

    Flickable {
        id: scroll
        anchors.fill: parent
        contentHeight: Math.max(height, card.implicitHeight + 2 * Theme.s5)
        boundsBehavior: Flickable.StopAtBounds
        clip: true

        ColumnLayout {
            id: card
            width: Math.min(scroll.width - 2 * Theme.s5, Theme.px(560))
            anchors.horizontalCenter: parent.horizontalCenter
            y: Math.max(Theme.s5, (scroll.height - implicitHeight) / 2)
            spacing: Theme.s4

            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.s3
                Brand {
                    size: Theme.px(40)
                }
                Txt {
                    objectName: "wizardProgress"
                    text: App.trArgs("wizard-step-of", JSON.stringify({ n: root.step + 1, total: root.steps.length }), App.revision)
                    color: Theme.muted
                    Layout.fillWidth: true
                    Accessible.role: Accessible.StaticText
                    Accessible.name: text
                }
                AppButton {
                    objectName: "wizardSkipAll"
                    visible: root.step < root.last
                    kind: "ghost"
                    text: App.tr("wizard-skip-all", App.revision)
                    Accessible.description: App.tr("wizard-skip-all-hint", App.revision)
                    onClicked: root.finish()
                }
            }
            // The step bar: one segment per step, the done ones lit. Text above says the same.
            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.s1
                Accessible.ignored: true
                Repeater {
                    model: root.steps.length
                    delegate: Rectangle {
                        required property int index
                        Layout.fillWidth: true
                        Layout.preferredHeight: Theme.px(4)
                        radius: 2
                        color: index <= root.step ? Theme.accent : Theme.line
                    }
                }
            }
            Txt {
                id: heading
                objectName: "wizardHeading"
                text: App.tr("wizard-title-" + root.stepId, App.revision)
                font.bold: true
                font.pixelSize: Theme.fontTitle
                Layout.fillWidth: true
                Layout.topMargin: Theme.s2
                Accessible.role: Accessible.Heading
                Accessible.name: text
                // The heading takes the focus at each step (so a screen reader says where the person
                // is) and is part of the Tab order, with a visible ring.
                activeFocusOnTab: true
                // Enter on the heading goes on, as the primary button does.
                Keys.onReturnPressed: root.next()
                Keys.onEnterPressed: root.next()
                Rectangle {
                    anchors.fill: parent
                    anchors.margins: -Theme.px(4)
                    color: "transparent"
                    radius: Theme.radiusS
                    border.width: 2
                    border.color: Theme.focus
                    visible: heading.activeFocus
                }
            }

            // ---- welcome ----
            ColumnLayout {
                objectName: "wizardStepWelcome"
                visible: root.stepId === "welcome"
                spacing: Theme.s3
                Layout.fillWidth: true
                Txt {
                    text: App.tr("wizard-welcome-text", App.revision)
                    Layout.fillWidth: true
                }
                Txt {
                    text: App.tr("wizard-welcome-privacy", App.revision)
                    color: Theme.muted
                    Layout.fillWidth: true
                }
            }

            // ---- language ----
            ColumnLayout {
                objectName: "wizardStepLanguage"
                visible: root.stepId === "language"
                spacing: Theme.s3
                Layout.fillWidth: true
                Txt {
                    text: App.tr("wizard-language-text", App.revision)
                    Layout.fillWidth: true
                }
                ChoiceRow {
                    Layout.fillWidth: true
                    title: App.tr("settings-language", App.revision)
                    current: App.language
                    choices: [
                        { value: "en", label: App.tr("language-name-en", App.revision) },
                        { value: "de", label: App.tr("language-name-de", App.revision) },
                        { value: "fr", label: App.tr("language-name-fr", App.revision) }
                    ]
                    onPicked: value => App.setLanguage(value)
                }
            }

            // ---- look ----
            ColumnLayout {
                objectName: "wizardStepLook"
                visible: root.stepId === "look"
                spacing: Theme.s3
                Layout.fillWidth: true
                Txt {
                    text: App.tr("wizard-look-text", App.revision)
                    Layout.fillWidth: true
                }
                ChoiceRow {
                    Layout.fillWidth: true
                    title: App.tr("settings-theme", App.revision)
                    current: App.theme
                    choices: root.themeIds.map(id => ({ value: id, label: App.tr("theme-" + id, App.revision) }))
                    onPicked: value => App.setTheme(value)
                }
                SwitchRow {
                    Layout.fillWidth: true
                    label: App.tr("view-compact", App.revision)
                    hint: App.tr("view-compact-hint", App.revision)
                    value: App.compact
                    onToggledTo: on => App.setUi("compact", String(on))
                }
            }

            // ---- privacy ----
            ColumnLayout {
                objectName: "wizardStepPrivacy"
                visible: root.stepId === "privacy"
                spacing: Theme.s3
                Layout.fillWidth: true
                Txt {
                    text: App.tr("wizard-privacy-text", App.revision)
                    Layout.fillWidth: true
                }
                SwitchRow {
                    objectName: "wizardExternal"
                    Layout.fillWidth: true
                    label: App.tr("privacy-external-on-click", App.revision)
                    hint: App.tr("wizard-privacy-external-hint", App.revision)
                    value: App.loadExternalOnClick
                    enabled: Util.policyLock(App.policyJson, "load_external_on_click") === null
                    onToggledTo: on => App.setLoadExternalOnClick(on)
                }
                SwitchRow {
                    objectName: "wizardPreviews"
                    Layout.fillWidth: true
                    label: App.tr("privacy-link-previews", App.revision)
                    hint: App.tr("wizard-privacy-previews-hint", App.revision)
                    value: LinkPreviews.enabled
                    onToggledTo: on => LinkPreviews.setEnabled(on)
                }
                SwitchRow {
                    objectName: "wizardUpdates"
                    Layout.fillWidth: true
                    label: App.tr("update-switch", App.revision)
                    hint: App.tr("wizard-privacy-updates-hint", App.revision)
                    value: App.checkUpdates
                    enabled: Util.policyLock(App.policyJson, "check_updates") === null
                    onToggledTo: on => App.setCheckUpdates(on)
                }
                Txt {
                    text: App.tr("wizard-privacy-more", App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
            }

            // ---- first account ----
            ColumnLayout {
                objectName: "wizardStepAccount"
                visible: root.stepId === "account"
                spacing: Theme.s3
                Layout.fillWidth: true
                Txt {
                    text: App.tr("wizard-account-text", App.revision)
                    Layout.fillWidth: true
                }
                Txt {
                    objectName: "wizardAccountState"
                    text: App.tr(App.signedIn ? "wizard-account-have" : "wizard-account-none", App.revision)
                    color: App.signedIn ? Theme.success : Theme.muted
                    font.bold: App.signedIn
                    Layout.fillWidth: true
                }
                AppButton {
                    objectName: "wizardAddAccount"
                    kind: App.signedIn ? "secondary" : "primary"
                    glyph: "plus"
                    text: App.tr(App.signedIn ? "wizard-account-add-another" : "wizard-account-add", App.revision)
                    onClicked: root.addAccount()
                }
            }

            // ---- notifications ----
            ColumnLayout {
                objectName: "wizardStepNotify"
                visible: root.stepId === "notify"
                spacing: Theme.s3
                Layout.fillWidth: true
                Txt {
                    text: App.tr("wizard-notify-text", App.revision)
                    Layout.fillWidth: true
                }
                SwitchRow {
                    objectName: "wizardNotifyOn"
                    Layout.fillWidth: true
                    label: App.tr("wizard-notify-on", App.revision)
                    hint: App.tr("wizard-notify-on-hint", App.revision)
                    value: root.notifyPrefs.all.enabled !== false
                    onToggledTo: on => Notifications.setEnabled("", on)
                }
                SwitchRow {
                    objectName: "wizardNotifyHide"
                    Layout.fillWidth: true
                    label: App.tr("privacy-hide-notification-text", App.revision)
                    hint: App.tr("privacy-hide-notification-text-hint", App.revision)
                    value: App.notificationHideContent
                    enabled: Util.policyLock(App.policyJson, "notification_hide_content") === null
                    onToggledTo: on => App.setNotificationHideContent(on)
                }
                SwitchRow {
                    objectName: "wizardTray"
                    visible: Notifications.trayAvailable
                    Layout.fillWidth: true
                    label: App.tr("notify-close-to-tray", App.revision)
                    hint: App.tr("notify-close-to-tray-hint", App.revision)
                    value: Notifications.closeToTray
                    onToggledTo: on => Notifications.setCloseToTray(on)
                }
            }

            // ---- done ----
            ColumnLayout {
                objectName: "wizardStepDone"
                visible: root.stepId === "done"
                spacing: Theme.s3
                Layout.fillWidth: true
                Txt {
                    text: App.tr("wizard-done-text", App.revision)
                    Layout.fillWidth: true
                }
                Txt {
                    text: App.tr("wizard-done-help", App.revision)
                    color: Theme.muted
                    Layout.fillWidth: true
                }
            }

            // The buttons: Back at the left, Skip and Next at the right; in a narrow window (or with
            // long words) they wrap into a second line instead of leaving the window.
            Flow {
                id: nav
                Layout.fillWidth: true
                Layout.topMargin: Theme.s3
                spacing: Theme.s2
                AppButton {
                    id: backButton
                    objectName: "wizardBack"
                    visible: root.step > 0
                    kind: "ghost"
                    glyph: "caret-left"
                    text: App.tr("wizard-back", App.revision)
                    onClicked: root.back()
                }
                Item {
                    // The room that is left pushes the other buttons to the right.
                    height: 1
                    width: Math.max(0, nav.width - 1 - (backButton.visible ? backButton.width + nav.spacing : 0)
                        - (skipButton.visible ? skipButton.width + nav.spacing : 0) - nextButton.width - nav.spacing)
                }
                AppButton {
                    id: skipButton
                    objectName: "wizardSkipStep"
                    visible: root.step > 0 && root.step < root.last
                    kind: "ghost"
                    text: App.tr("wizard-skip-step", App.revision)
                    onClicked: root.next()
                }
                AppButton {
                    id: nextButton
                    objectName: "wizardNext"
                    kind: "primary"
                    text: App.tr(root.step >= root.last ? "wizard-finish" : "wizard-next", App.revision)
                    onClicked: root.next()
                }
            }
        }
    }
}
