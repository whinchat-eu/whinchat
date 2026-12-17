import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// The colour of an account. The ring keeps any colour visible on light and dark
// surfaces; text on it (the abbreviation) is picked from the colour's luminance.
// Hover shows the account's label and abbreviation; they are the accessible name.
Rectangle {
    id: root
    property color accountColor: Theme.muted
    property string abbr
    property string label
    property int size: Theme.px(12)
    property bool showAbbr: false
    property bool night: false
    property bool tip: true
    readonly property string description: label !== "" ? label + " (" + abbr + ")" : abbr

    width: size
    height: size
    radius: size / 2
    color: accountColor
    border.width: 1
    border.color: night ? Theme.sidebarOutline : Theme.outline
    Accessible.role: Accessible.StaticText
    Accessible.name: description

    Txt {
        visible: root.showAbbr
        anchors.centerIn: parent
        text: root.abbr
        color: Util.isLight(String(root.accountColor)) ? Theme.accentText : Theme.avatarText
        font.bold: true
        font.pixelSize: Math.max(9, root.size * (root.abbr.length > 2 ? 0.3 : 0.38))
        wrapMode: Text.NoWrap
    }
    HoverHandler { id: hover }
    ToolTip.text: root.description
    ToolTip.visible: tip && hover.hovered && root.description !== ""
    ToolTip.delay: 500
}
