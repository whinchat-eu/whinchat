import QtQuick
import QtQuick.Layouts
import eu.whinchat.app
import "PanicKeys.js" as PanicKeys

// Calls: the devices (with a level meter and a camera preview, both only while a button is
// pressed), echo cancellation, noise suppression and automatic gain, push to talk, "Hide my IP
// address" and the notification of an incoming call. What the organisation forbids is not
// The ring tone (on or off, and its volume) is played by the core (`devices/ring.rs`).
// An incoming call does not ring out loud (no ring tone is built yet); the page says so.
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
    property bool unsupported: false
    // What the tests of this page ask the device layer for: the microphone level, the camera.
    property bool levelOn: false
    property bool previewOn: false

    function closePopups() {
        stopTests()
    }
    function applyTests() {
        if (levelOn || previewOn)
            CallDevices.testStart(levelOn, previewOn)
        else
            CallDevices.testStop()
    }
    function stopTests() {
        levelOn = false
        previewOn = false
        CallDevices.testStop()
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
        // A chosen device that is gone says so by its kind; the system's choice is used meanwhile.
        Repeater {
            model: [
                { name: "microphone", missing: CallDevices.microphoneMissing },
                { name: "speaker", missing: CallDevices.speakerMissing },
                { name: "camera", missing: CallDevices.cameraMissing }
            ]
            delegate: Txt {
                required property var modelData
                objectName: "deviceLost-" + modelData.name
                visible: modelData.missing
                text: App.trArgs("calls-device-lost", JSON.stringify({ name: App.tr("calls-" + modelData.name, App.revision) }), App.revision)
                color: Theme.danger
                Layout.fillWidth: true
                Accessible.role: Accessible.AlertMessage
            }
        }
        Txt {
            objectName: "deviceError"
            visible: CallDevices.error !== ""
            text: CallDevices.error !== "" ? App.tr(CallDevices.error, App.revision) : ""
            color: Theme.danger
            Layout.fillWidth: true
            Accessible.role: Accessible.AlertMessage
        }
        ChoiceRow {
            objectName: "microphoneChoice"
            title: App.tr("calls-microphone", App.revision)
            choices: root.choices(CallDevices.microphonesJson)
            current: CallDevices.microphoneId
            onPicked: value => CallDevices.setMicrophone(value)
        }
        // The level meter: the microphone is open only while it runs.
        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.s3
            AppButton {
                objectName: "levelButton"
                glyph: "microphone"
                text: App.tr(root.levelOn ? "calls-level-stop" : "calls-level-start", App.revision)
                onClicked: {
                    root.levelOn = !root.levelOn
                    root.applyTests()
                }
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
            current: CallDevices.speakerId
            onPicked: value => CallDevices.setSpeaker(value)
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
                current: CallDevices.cameraId
                onPicked: value => CallDevices.setCamera(value)
            }
            RowLayout {
                spacing: Theme.s3
                AppButton {
                    objectName: "previewButton"
                    glyph: "video-camera"
                    text: App.tr(root.previewOn ? "calls-preview-stop" : "calls-preview-start", App.revision)
                    onClicked: {
                        root.previewOn = !root.previewOn
                        root.applyTests()
                    }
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
                visible: root.previewOn
                Layout.preferredWidth: Theme.px(240)
                Layout.preferredHeight: Theme.px(135)
                radius: Theme.radiusM
                color: Theme.card
                border.color: Theme.line
                clip: true
                Image {
                    anchors.fill: parent
                    source: CallDevices.previewUrl(CallDevices.previewRevision)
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
        value: CallDevices.echoCancel
        onToggledTo: on => CallDevices.enableEchoCancel(on)
    }
    SwitchRow {
        objectName: "noiseSwitch"
        visible: root.allowed
        Layout.fillWidth: true
        label: App.tr("calls-noise", App.revision)
        hint: App.tr("calls-noise-hint", App.revision)
        value: CallDevices.noiseSuppress
        onToggledTo: on => CallDevices.enableNoiseSuppress(on)
    }
    SwitchRow {
        objectName: "gainSwitch"
        visible: root.allowed
        Layout.fillWidth: true
        label: App.tr("calls-gain", App.revision)
        hint: App.tr("calls-gain-hint", App.revision)
        value: CallDevices.autoGain
        onToggledTo: on => CallDevices.enableAutoGain(on)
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
            value: CallDevices.pushToTalk
            onToggledTo: on => CallDevices.enablePushToTalk(on)
        }
        RowLayout {
            visible: CallDevices.pushToTalk
            spacing: Theme.s3
            Layout.fillWidth: true
            Txt {
                objectName: "pttKey"
                text: root.capturing ? App.tr("calls-ptt-press", App.revision) : (CallDevices.pttKey || App.tr("calls-ptt-none", App.revision))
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
                    root.unsupported = false
                    if (root.capturing)
                        capture.forceActiveFocus()
                }
            }
        }
        // Takes the next key (a letter, a digit, Space or F1 to F12); Esc leaves.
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
                if (event.key === Qt.Key_Shift || event.key === Qt.Key_Control || event.key === Qt.Key_Alt
                        || event.key === Qt.Key_Meta)
                    return
                const m = event.modifiers
                const name = CallDevices.pttKeyName(event.key)
                root.unsupported = name === "" || (m & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier)) !== 0
                if (root.unsupported)
                    return
                // The key of the panic lock (or a key the app uses) cannot also be the one to talk.
                if (PanicKeys.isReserved(name) || name === Privacy.panicShortcut) {
                    root.refused = name
                    return
                }
                root.refused = ""
                root.unsupported = false
                if (CallDevices.choosePttKey(name)) {
                    root.capturing = false
                    change.forceActiveFocus()
                } else {
                    root.unsupported = true
                }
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
        Txt {
            objectName: "pttUnsupported"
            visible: root.unsupported
            text: App.tr("calls-ptt-unsupported", App.revision)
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
        value: App.callsHideIp
        enabled: Util.policyLock(App.policyJson, "calls_hide_ip") === null
        onToggledTo: on => App.setCallsHideIp(on)
    }
    PolicyNote {
        objectName: "callsPolicyNote"
        lockKey: "calls_hide_ip"
    }
    Txt {
        visible: root.allowed && !App.callsHideIp
        objectName: "hideIpWarning"
        text: App.tr("calls-hide-ip-off", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
        Layout.fillWidth: true
    }

    // ---- the ring: its sound (made in the program, docs/calls.md) and the notification ----
    ColumnLayout {
        objectName: "ringSection"
        visible: root.allowed
        Layout.fillWidth: true
        spacing: Theme.s2
        SwitchRow {
            objectName: "ringSoundSwitch"
            Layout.fillWidth: true
            label: App.tr("calls-ring-sound", App.revision)
            hint: App.tr("calls-ring-sound-hint", App.revision)
            value: root.prefs.ringSound !== false
            onToggledTo: on => Calls.setPref("ringSound", String(on))
        }
        RowLayout {
            visible: root.prefs.ringSound !== false
            Layout.fillWidth: true
            spacing: Theme.s3
            AppSlider {
                id: ringVolume
                objectName: "ringVolumeSlider"
                from: 0
                to: 100
                stepSize: 5
                value: root.prefs.ringVolume === undefined ? 70 : root.prefs.ringVolume
                Layout.fillWidth: true
                Accessible.name: App.tr("calls-ring-volume", App.revision)
                onCommitted: v => Calls.setPref("ringVolume", String(Math.round(v)))
            }
            Txt {
                text: App.trArgs("calls-ring-volume-value", JSON.stringify({ n: Math.round(ringVolume.value) }), App.revision)
                font.bold: true
                wrapMode: Text.NoWrap
                Layout.preferredWidth: Theme.px(72)
                horizontalAlignment: Text.AlignRight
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
