import QtQuick
import eu.whinchat.app

// The last error with a close button; visible only while App.errorText is set. The reason is the
// core's text; the title (what was being done), the next step and the technical details come
// with it as App.errorInfo (core/errinfo.rs).
ProblemNotice {
    objectName: "errorBar"
    readonly property var info: Util.parseObject(App.errorInfo) || ({})
    visible: App.errorText !== ""
    title: info.title || ""
    message: App.errorText
    next: info.next || ""
    detail: info.detail || ""
    onDismissed: App.clearError()
    // A new error starts folded.
    onMessageChanged: expanded = false
}
