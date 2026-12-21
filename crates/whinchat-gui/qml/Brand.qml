import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The bird. On dark surfaces the night-blue app icon is used (see assets/branding).
Image {
    property int size: Theme.px(96)
    property bool night: Theme.dark
    property bool small: false

    width: size
    height: size
    Layout.preferredWidth: size
    Layout.preferredHeight: size
    sourceSize: Qt.size(size * 2, size * 2)
    source: night ? (small ? "assets/brand/whinchat-icon-dark-small.svg" : "assets/brand/whinchat-icon-dark.svg")
        : "assets/brand/whinchat-symbol.svg"
    Accessible.ignored: true
}
