import QtQuick
import QtQuick.Layouts
import eu.whinchat.app
import "PanicKeys.js" as PanicKeys

// Calls: the devices (with a level meter and a camera preview, both only while a button is
// pressed), echo cancellation and noise suppression, push to talk, "Hide my IP address", the ring
// and the notification of an incoming call. What the organisation forbids is not offered, and
// says so. Nothing on this page opens a device until the person asks for the test.
SettingsPage {
    id: root
    title: App.tr("settings-page-calls", App.revision)

    readonly property var rules: Util.parseObject(Calls.rulesJson) || ({})
    readonly property var prefs: rules.prefs || ({})
    readonly property bool allowed: rules.callsAllowed !== false
    readonly property bool videoAllowed: rules.videoAllowed !== false
    // The key for push to talk is being captured.
    property bool capturing: false
    property string refused: ""

    function closePopups() {
        stopTests()
    }
    function stopTests() {
        CallDevices.stopLevel()
        CallDevices.stopPreview()
        capturing = false
    }
    // Leaving the page (or the settings) closes the microphone and the camera again.
    onVisibleChanged: if (!visible) stopTests()
    Component.onDestruction: stopTests()

    // The device lists with the system's own choice first.
    function choices(json) {
        const out = [{ value: "", label: App.tr("calls-device-default", App.revision) }]
        for (const d of Util.parse(json))
            out.push({ value: d.id, label: d.name })
        return out
    }

    Txt {
        text: App.tr("calls-intro", App.revision)
        color: Theme.muted
        Layout.fillWidth: true
    }
    Txt {
        objectName: "callsForbidden"
        visible: !root.allowed
        text: App.tr("calls-policy-off", App.revision)
        color: Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }

    // ---- devices ----
    ColumnLayout {
        objectName: "devicesSection"
        visible: root.allowed
        Layout.fillWidth: true
        spacing: Theme.s3
        Txt {
            text: App.tr("calls-devices", App.revision)
            font.bold: true
            font.pixelSize: Theme.fontLarge
            Layout.fillWidth: true
            Accessible.role: Accessible.Heading
        }
        Txt {
            objectName: "deviceLost"
            visible: CallDevices.lost !== ""
            text: App.trArgs("calls-device-lost", JSON.stringify({ name: CallDevices.lost }), App.revision)
            color: Theme.danger
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        ChoiceRow {
            objectName: "microphoneChoice"
            title: App.tr("calls-microphone", App.revision)
            choices: root.choices(CallDevices.microphonesJson)
            current: CallDevices.microphone
            onPicked: value => CallDevices.selectMicrophone(value)
        }
        // The level meter: the microphone is open only while it runs.
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.s3
            AppButton {
                objectName: "levelButton"
                glyph: "microphone"
                text: App.tr(CallDevices.levelOn ? "calls-level-stop" : "calls-level-start", App.revision)
                onClicked: CallDevices.levelOn ? CallDevices.stopLevel() : CallDevices.startLevel()
            }
            Rectangle {
                id: meter
                objectName: "levelMeter"
                Layout.fillWidth: true
                implicitHeight: Theme.px(10)
                radius: height / 2
                color: Theme.line
                Accessible.role: Accessible.ProgressBar
                Accessible.name: App.tr("calls-level", App.revision)
                Rectangle {
                    width: parent.width * Math.max(0, Math.min(1, CallDevices.level))
                    height: parent.height
                    radius: height / 2
                    color: Theme.accent
                }
            }
        }
        ChoiceRow {
            objectName: "speakerChoice"
            title: App.tr("calls-speaker", App.revision)
            choices: root.choices(CallDevices.speakersJson)
            current: CallDevices.speaker
            onPicked: value => CallDevices.selectSpeaker(value)
        }
        ColumnLayout {
            objectName: "cameraSection"
            visible: root.videoAllowed
            Layout.fillWidth: true
            spacing: Theme.s3
            ChoiceRow {
                objectName: "cameraChoice"
                title: App.tr("calls-camera", App.revision)
                choices: root.choices(CallDevices.camerasJson)
                current: CallDevices.camera
                onPicked: value => CallDevices.selectCamera(value)
            }
            RowLayout {
                spacing: Theme.s3
                AppButton {
                    objectName: "previewButton"
                    glyph: "video-camera"
                    text: App.tr(CallDevices.previewOn ? "calls-preview-stop" : "calls-preview-start", App.revision)
                    onClicked: CallDevices.previewOn ? CallDevices.stopPreview() : CallDevices.startPreview()
                }
                Txt {
                    text: App.tr("calls-preview-hint", App.revision)
                    color: Theme.muted
                    font.pixelSize: Theme.fontSmall
                    Layout.fillWidth: true
                }
            }
            Rectangle {
                objectName: "previewBox"
                visible: CallDevices.previewOn
                Layout.preferredWidth: Theme.px(240)
                Layout.preferredHeight: Theme.px(135)
                radius: Theme.radiusM
                color: Theme.card
                border.color: Theme.line
                clip: true
                Image {
                    anchors.fill: parent
                    source: CallDevices.previewUrl
                    cache: false
                    fillMode: Image.PreserveAspectFit
                    Accessible.ignored: true
                }
                Accessible.role: Accessible.Graphic
                Accessible.name: App.tr("calls-preview", App.revision)
            }
        }
        Txt {
            text: App.tr("calls-devices-note", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
    }

    // ---- sound processing ----
    SwitchRow {
        objectName: "echoSwitch"
        visible: root.allowed
        Layout.fillWidth: true
        label: App.tr("calls-echo", App.revision)
        hint: App.tr("calls-echo-hint", App.revision)
        value: root.prefs.echoCancel === true
        onToggledTo: on => Calls.setPref("echoCancel", String(on))
    }
    SwitchRow {
        objectName: "noiseSwitch"
        visible: root.allowed
        Layout.fillWidth: true
        label: App.tr("calls-noise", App.revision)
        hint: App.tr("calls-noise-hint", App.revision)
        value: root.prefs.noiseSuppress === true
        onToggledTo: on => Calls.setPref("noiseSuppress", String(on))
    }

    // ---- push to talk ----
    ColumnLayout {
        objectName: "pttSection"
        visible: root.allowed
        Layout.fillWidth: true
        spacing: Theme.s2
        SwitchRow {
            objectName: "pttSwitch"
            Layout.fillWidth: true
            label: App.tr("calls-ptt", App.revision)
            hint: App.tr("calls-ptt-hint", App.revision)
            value: root.prefs.pttEnabled === true
            onToggledTo: on => {
                Calls.setPref("pttEnabled", String(on))
                CallDevices.setPushToTalk(on)
            }
        }
        RowLayout {
            visible: root.prefs.pttEnabled === true
            spacing: Theme.s3
            Layout.fillWidth: true
            Txt {
                objectName: "pttKey"
                text: root.capturing ? App.tr("calls-ptt-press", App.revision) : (root.prefs.pttKey || App.tr("calls-ptt-none", App.revision))
                font.family: "monospace"
                Layout.fillWidth: true
                Accessible.name: App.tr("calls-ptt-key", App.revision) + ": " + text
            }
            AppButton {
                id: change
                objectName: "pttChange"
                text: App.tr(root.capturing ? "dialog-cancel" : "calls-ptt-change", App.revision)
                onClicked: {
                    root.capturing = !root.capturing
                    root.refused = ""
                    if (root.capturing)
                        capture.forceActiveFocus()
                }
            }
            AppButton {
                objectName: "pttClear"
                visible: (root.prefs.pttKey || "") !== "" && !root.capturing
                text: App.tr("calls-ptt-clear", App.revision)
                onClicked: Calls.setPref("pttKey", "")
            }
        }
        // Takes the next key combination; Esc leaves.
        Item {
            id: capture
            objectName: "pttCapture"
            width: 1
            height: 1
            focus: root.capturing
            Keys.onPressed: event => {
                event.accepted = true
                if (event.key === Qt.Key_Escape) {
                    root.capturing = false
                    return
                }
                const m = event.modifiers
                const s = PanicKeys.sequenceOf(event.key, (m & Qt.ControlModifier) !== 0,
                    (m & Qt.AltModifier) !== 0, (m & Qt.ShiftModifier) !== 0, (m & Qt.MetaModifier) !== 0)
                if (s === "")
                    return
                if (PanicKeys.isReserved(s) || s === Privacy.panicShortcut) {
                    root.refused = s
                    return
                }
                root.refused = ""
                Calls.setPref("pttKey", s)
                root.capturing = false
                change.forceActiveFocus()
            }
        }
        Txt {
            objectName: "pttRefused"
            visible: root.refused !== ""
            text: App.trArgs("calls-ptt-reserved", JSON.stringify({ keys: root.refused }), App.revision)
            color: Theme.danger
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
    }

    // ---- privacy ----
    SwitchRow {
        objectName: "hideIpSwitch"
        visible: root.allowed
        Layout.fillWidth: true
        label: App.tr("calls-hide-ip", App.revision)
        hint: App.tr("calls-hide-ip-hint", App.revision)
        value: root.prefs.hideIp === true
        onToggledTo: on => Calls.setPref("hideIp", String(on))
    }
    Txt {
        visible: root.allowed && root.prefs.hideIp !== true
        objectName: "hideIpWarning"
        text: App.tr("calls-hide-ip-off", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }

    // ---- the ring ----
    ColumnLayout {
        objectName: "ringSection"
        visible: root.allowed
        Layout.fillWidth: true
        spacing: Theme.s2
        SwitchRow {
            objectName: "ringSwitch"
            Layout.fillWidth: true
            label: App.tr("calls-ring", App.revision)
            hint: App.tr("calls-ring-hint", App.revision)
            value: root.prefs.ringSound === true
            onToggledTo: on => Calls.setPref("ringSound", String(on))
        }
        RowLayout {
            visible: root.prefs.ringSound === true
            Layout.fillWidth: true
            spacing: Theme.s3
            Txt {
                text: App.tr("calls-ring-volume", App.revision)
                Layout.fillWidth: false
            }
            AppSlider {
                objectName: "ringVolume"
                from: 0
                to: 100
                stepSize: 5
                value: root.prefs.ringVolume !== undefined ? root.prefs.ringVolume : 70
                Layout.fillWidth: true
                Accessible.name: App.tr("calls-ring-volume", App.revision)
                onCommitted: v => Calls.setPref("ringVolume", String(Math.round(v)))
            }
            AppButton {
                text: App.tr("calls-ring-test", App.revision)
                onClicked: CallDevices.playRing(root.prefs.ringVolume)
            }
        }
        SwitchRow {
            objectName: "notifySwitch"
            Layout.fillWidth: true
            label: App.tr("calls-notify", App.revision)
            hint: App.tr("calls-notify-hint", App.revision)
            value: root.prefs.notify === true
            onToggledTo: on => Calls.setPref("notify", String(on))
        }
        Txt {
            text: App.tr("calls-quiet-note", App.revision)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
        }
    }
}
