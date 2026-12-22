pragma Singleton
import QtQuick

// Mock of the `CallDevices` singleton (the device layer of calls): the lists of microphones,
// speakers and cameras, the chosen ones, the level meter, the camera preview, hot-plug and push
// to talk. Names and members follow bridge/calldevices_stub.rs, which the real device layer
// replaces. The calls the interface made are recorded in `actions`.
QtObject {
    id: root

    property var actions: []
    property string microphonesJson: JSON.stringify([{ id: "mic1", name: "Synthetic microphone" }, { id: "mic2", name: "Second microphone" }])
    property string speakersJson: JSON.stringify([{ id: "spk1", name: "Synthetic speaker" }])
    property string camerasJson: JSON.stringify([{ id: "cam1", name: "Synthetic camera" }])
    property string microphone: "mic1"
    property string speaker: "spk1"
    property string camera: "cam1"
    // 0 to 1 while a test of the microphone runs.
    property real level: 0
    property bool levelOn: false
    property bool previewOn: false
    property string previewUrl: ""
    // A device that went away during the call, `""` for none.
    property string lost: ""
    property bool pushToTalkOn: false
    property bool pttDown: false

    function note(name, args) {
        const a = actions.slice()
        a.push({ name: name, args: args })
        actions = a
    }
    function init() {}
    function selectMicrophone(id) { note("selectMicrophone", [id]); microphone = id }
    function selectSpeaker(id) { note("selectSpeaker", [id]); speaker = id }
    function selectCamera(id) { note("selectCamera", [id]); camera = id }
    function startLevel() { note("startLevel", []); levelOn = true }
    function stopLevel() { note("stopLevel", []); levelOn = false; level = 0 }
    function startPreview() { note("startPreview", []); previewOn = true }
    function stopPreview() { note("stopPreview", []); previewOn = false }
    function setPushToTalk(on) { note("setPushToTalk", [on]); pushToTalkOn = on }
    function pttPressed(down) { note("pttPressed", [down]); pttDown = down }
    // The ring: played through the speaker by the device layer.
    function playRing(volume) { note("playRing", [volume]) }
    function stopRing() { note("stopRing", []) }
}
