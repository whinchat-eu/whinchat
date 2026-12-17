pragma Singleton
import QtQuick

// Mock of the `Notifications` singleton from docs/gui-contract.md: the settings of the
// notifications per area, the pause, the unread number for the window title, the tray state.
QtObject {
    id: root

    property var prefs: ({ version: 1, closeToTray: false,
                           all: { enabled: true, hideContent: false,
                                  schedule: [{ days: [1, 2, 3, 4, 5], start: "22:00", end: "07:00" }] },
                           areas: [{ id: "p", enabled: true, hideContent: true, schedule: [] }] })
    readonly property string prefsJson: JSON.stringify(prefs)
    property double pausedUntilMs: 0
    readonly property bool closeToTray: prefs.closeToTray
    property int unread: 0
    property int showRequest: 0
    property int quitRequest: 0
    // `""` for a real sink; in the demo the list of what would have been shown
    property string recordedJson: ""
    // a tray host shows the icon
    property bool trayAvailable: false
    // closing the window leaves the program in the tray: chosen and a tray is there
    readonly property bool keepInTray: closeToTray && trayAvailable
    property var lastWindowActive: null

    function init() {}
    function entry(area) {
        if (area === "")
            return prefs.all
        let e = prefs.areas.find(a => a.id === area)
        if (!e) {
            e = Object.assign({ id: area }, JSON.parse(JSON.stringify(prefs.all)))
            prefs.areas.push(e)
        }
        return e
    }
    function touch() { prefs = JSON.parse(JSON.stringify(prefs)) }
    function setEnabled(area, on) { entry(area).enabled = on; touch() }
    function setHideContent(area, on) { entry(area).hideContent = on; touch() }
    function setSchedule(area, json) { entry(area).schedule = JSON.parse(json); touch() }
    function resetArea(area) { prefs.areas = prefs.areas.filter(a => a.id !== area); touch() }
    function setCloseToTray(on) { prefs.closeToTray = on; touch() }
    function pause(how) {
        const minutes = { "30m": 30, "1h": 60, "tomorrow": 14 * 60 }
        pausedUntilMs = how === "off" ? 0 : Date.now() + minutes[how] * 60000
    }
    function windowActive(on) { lastWindowActive = on }
    function openConversation(account, conv) { showRequest += 1 }
    function showWindow() { showRequest += 1 }
}
