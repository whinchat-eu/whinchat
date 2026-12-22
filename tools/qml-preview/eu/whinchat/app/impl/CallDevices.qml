pragma Singleton
import QtQuick

// Mock of the `CallDevices` singleton (docs/device-privacy.md): the lists of microphones,
// speakers and cameras, the choices, the processing switches, push-to-talk, the settings test
// (level meter, camera preview) and the hot-plug refresh. Nothing is opened; `calls` records what
// the interface asked for. A test plugs devices in and out with `plug` and `unplug`.
QtObject {
    id: root

    property int revision: 0
    property var microphones: [{ id: "mock-mic-1", name: "Mock microphone", isDefault: true }]
    property var speakers: [{ id: "mock-speaker-1", name: "Mock speakers", isDefault: true }]
    property var cameras: [{ id: "mock-camera-1", name: "Mock camera", isDefault: true }]
    readonly property string microphonesJson: JSON.stringify(microphones)
    readonly property string speakersJson: JSON.stringify(speakers)
    readonly property string camerasJson: JSON.stringify(cameras)
    property string microphoneId: ""
    property string speakerId: ""
    property string cameraId: ""
    readonly property bool microphoneMissing: microphoneId !== "" && !microphones.some(d => d.id === microphoneId)
    readonly property bool speakerMissing: speakerId !== "" && !speakers.some(d => d.id === speakerId)
    readonly property bool cameraMissing: cameraId !== "" && !cameras.some(d => d.id === cameraId)
    property bool echoCancel: true
    property bool noiseSuppress: true
    property bool autoGain: false
    property bool pushToTalk: false
    property string pttKey: "Space"
    readonly property int pttKeyCode: pttKey === "Space" ? 0x20 : pttKey.length === 1 ? pttKey.charCodeAt(0)
        : /^F([1-9]|1[0-2])$/.test(pttKey) ? 0x01000030 + Number(pttKey.slice(1)) - 1 : 0
    property bool cameraOffWhenHidden: true
    property bool testing: false
    property real level: 0
    property real peak: 0
    property int previewRevision: 0
    property int remoteRevision: 0
    property bool microphoneOpen: testing
    property bool cameraOpen: false
    readonly property bool devicesOpen: microphoneOpen || cameraOpen
    property bool transmitting: false
    property bool real: false
    property string error: ""

    property var calls: []
    property bool watching: false
    property bool held: false

    function note(name, args) {
        const c = calls.slice()
        c.push({ name: name, args: args })
        calls = c
    }
    function init() {}
    function refresh() { note("refresh", []) }
    function watch(on) { watching = on; note("watch", [on]) }
    function setMicrophone(id) { note("setMicrophone", [id]); microphoneId = id }
    function setSpeaker(id) { note("setSpeaker", [id]); speakerId = id }
    function setCamera(id) { note("setCamera", [id]); cameraId = id }
    function enableEchoCancel(on) { note("enableEchoCancel", [on]); echoCancel = on }
    function enableNoiseSuppress(on) { note("enableNoiseSuppress", [on]); noiseSuppress = on }
    function enableAutoGain(on) { note("enableAutoGain", [on]); autoGain = on }
    function enablePushToTalk(on) { note("enablePushToTalk", [on]); pushToTalk = on }
    function choosePttKey(key) {
        note("choosePttKey", [key])
        if (key === "Space" || /^[A-Z0-9]$/.test(key) || /^F([1-9]|1[0-2])$/.test(key)) {
            pttKey = key
            return true
        }
        return false
    }
    function pttKeyName(code) {
        if (code === 0x20) return "Space"
        if ((code >= 0x41 && code <= 0x5a) || (code >= 0x30 && code <= 0x39)) return String.fromCharCode(code)
        if (code >= 0x01000030 && code <= 0x0100003b) return "F" + (code - 0x01000030 + 1)
        return ""
    }
    function pttPressed(isHeld) {
        note("pttPressed", [isHeld])
        held = pushToTalk && isHeld
        transmitting = !pushToTalk || held
    }
    function enableCameraOffWhenHidden(on) { note("enableCameraOffWhenHidden", [on]); cameraOffWhenHidden = on }
    function setWindowHidden(hidden) { note("setWindowHidden", [hidden]) }
    function setCallWindowHidden(hidden) { note("setCallWindowHidden", [hidden]) }
    function testStart(microphone, camera) {
        note("testStart", [microphone, camera])
        testing = microphone || camera
        microphoneOpen = microphone
        cameraOpen = camera
    }
    function testStop() {
        note("testStop", [])
        testing = false
        microphoneOpen = false
        cameraOpen = false
        level = 0
        peak = 0
    }
    function previewUrl(rev) { return cameraOpen ? "data:image/bmp;base64,Qk0=" : "" }
    // The QR scan (bridge/devices.rs): a test sets `scanResult` (what the decoder read) and
    // `scanStartError`; `scanning` is the camera of the scan.
    property bool scanning: false
    property string scanStartError: ""
    property var scanResult: ({})
    function scanStart() {
        note("scanStart", [])
        if (scanStartError !== "") return scanStartError
        scanning = true
        cameraOpen = true
        return ""
    }
    function scanStop() {
        note("scanStop", [])
        scanning = false
        cameraOpen = testing && cameraOpen
        scanResult = ({})
    }
    function scanPoll() { return JSON.stringify(Object.assign({ busy: false, kind: "", text: "", error: "", frames: 0 }, scanResult, { scanning: scanning })) }
    function scanFile(path) { note("scanFile", [path]) }
    function videoUrl(which, maxWidth, rev) { return "" }

    // For tests.
    function plug(kind, device) {
        const l = (kind === "camera" ? cameras : kind === "speaker" ? speakers : microphones).slice()
        l.push(device)
        if (kind === "camera") cameras = l; else if (kind === "speaker") speakers = l; else microphones = l
    }
    function unplug(kind, id) {
        const l = (kind === "camera" ? cameras : kind === "speaker" ? speakers : microphones).filter(d => d.id !== id)
        if (kind === "camera") cameras = l; else if (kind === "speaker") speakers = l; else microphones = l
    }
}
