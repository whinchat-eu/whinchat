pragma Singleton
import QtQuick

// All colours, spacing, radii and type sizes live here and nowhere else.
// Main.qml binds `mode` to App.theme (a singleton must not import its own module).
QtObject {
    id: root

    property string mode: "system"   // system, light or dark
    readonly property bool dark: mode === "dark"
        || (mode !== "light" && Qt.styleHints.colorScheme === Qt.ColorScheme.Dark)

    // Fonts: Atkinson Hyperlegible (SIL OFL), bundled.
    property FontLoader fontRegular: FontLoader {
        source: Qt.resolvedUrl("assets/fonts/AtkinsonHyperlegible-Regular.ttf")
    }
    property FontLoader fontBold: FontLoader {
        source: Qt.resolvedUrl("assets/fonts/AtkinsonHyperlegible-Bold.ttf")
    }
    readonly property string fontFamily: fontRegular.name

    // Surfaces
    readonly property color canvas: dark ? "#14283F" : "#F7EEE1"
    readonly property color panel: dark ? "#183049" : "#FFF9F0"
    readonly property color card: dark ? "#1D3857" : "#FFFFFF"
    readonly property color line: dark ? "#33506F" : "#D9C7AE"
    // Borders of inputs and buttons reach 3:1; `line` is for dividers only.
    readonly property color outline: dark ? "#6F8CAD" : "#857460"
    readonly property color hover: dark ? "#1F3A5A" : "#EEDFCB"
    readonly property color press: dark ? "#27476D" : "#E4D2BA"
    readonly property color scrim: dark ? "#99050D17" : "#8014283F"

    // Text
    readonly property color text: dark ? "#F3E6D6" : "#14283F"
    readonly property color muted: dark ? "#A8BACF" : "#55627A"
    readonly property color link: dark ? "#F59A4E" : "#A8430A"
    readonly property color focus: dark ? "#F59A4E" : "#24456B"

    // Accent (orange) and its text colour
    readonly property color accent: "#EF7A2E"
    readonly property color accentHover: "#F59A4E"
    readonly property color accentPress: "#E36A1F"
    readonly property color accentText: "#14283F"

    // Message bubbles
    readonly property color bubbleOther: dark ? "#20395A" : "#FFFFFF"
    readonly property color bubbleOtherText: text
    readonly property color bubbleOtherMuted: dark ? "#A8BACF" : "#55627A"
    readonly property color bubbleOwn: dark ? "#EF7A2E" : "#24456B"
    readonly property color bubbleOwnText: dark ? "#14283F" : "#FFFFFF"
    readonly property color bubbleOwnMuted: dark ? "#14283F" : "#C9D6E6"

    // Sidebar: night blue in both themes
    readonly property color sidebar: dark ? "#0B1928" : "#14283F"
    readonly property color sidebarHover: dark ? "#13263B" : "#1C3552"
    readonly property color sidebarSelected: dark ? "#1E3C5E" : "#264670"
    readonly property color sidebarField: dark ? "#122438" : "#1C3552"
    readonly property color sidebarOutline: "#6F89A8"
    readonly property color sidebarLine: dark ? "#1F3550" : "#2B4565"
    readonly property color sidebarText: "#F3E6D6"
    readonly property color sidebarMuted: "#A8BACF"
    readonly property color sidebarFocus: "#F59A4E"
    readonly property color rail: dark ? "#07121E" : "#0E1F33"
    readonly property color dangerFill: dark ? "#FF9B90" : "#B3261E"
    readonly property color dangerOn: dark ? "#14283F" : "#FFFFFF"

    // Status
    readonly property color success: dark ? "#5CC48A" : "#1E7A46"
    readonly property color danger: dark ? "#FF9B90" : "#B3261E"
    readonly property color dangerBg: dark ? "#44211F" : "#FBE0DC"
    readonly property color warn: dark ? "#F2B84B" : "#7A4F00"
    readonly property color warnBg: dark ? "#3A2F12" : "#FBEBC8"

    // Presence dot colours; the dot also differs in shape, never colour alone.
    function presenceColor(name, night) {
        const d = night || dark
        switch (name) {
        case "available": return d ? "#4CC38A" : "#1E8A4C"
        case "busy":
        case "dnd": return d ? "#FF6B63" : "#C62828"
        case "away":
        case "brb": return d ? "#F2B84B" : "#A86B00"
        default: return d ? "#8EA2BA" : "#6B7A8F"
        }
    }
    function presenceIcon(name) {
        switch (name) {
        case "available": return "check-circle-fill"
        case "busy": return "circle-fill"
        case "dnd": return "minus-circle-fill"
        case "away": return "clock-fill"
        case "brb": return "clock-countdown-fill"
        default: return "circle"
        }
    }
    // Protection level colours (green only for end-to-end and quantum-safe, red only for
    // unprotected). `night` picks the dark variant on the always dark sidebar.
    function levelColor(level, night) {
        const d = night || dark
        switch (level) {
        case "unprotected": return d ? "#FF7A70" : "#C62828"
        case "encrypted": return d ? "#8FB3DE" : "#3A6593"
        case "e2e":
        case "quantum": return d ? "#4CD08F" : "#1E7D4F"
        default: return d ? "#A8BACF" : "#55627A"
        }
    }
    function levelIcon(level) {
        return level === "unprotected" || level === "encrypted" || level === "e2e" || level === "quantum"
            ? "security-" + level : "circle"
    }
    // Offered account colours: mid tones that stay readable on light and dark surfaces.
    readonly property var accountPalette: ["#3A6593", "#1E7D4F", "#C2570C", "#8A3B9E", "#B3261E",
        "#0E7C86", "#B8860B", "#5B5FC7", "#C0397A", "#5E6B7D"]
    // Avatar fills; white text reaches AA on each.
    readonly property var avatarColors: ["#3A6593", "#2D6A5B", "#8F4A14", "#486A2E", "#8A3B3B", "#4F5D75"]
    readonly property color avatarText: "#FFFFFF"

    // Spacing, radii, sizes
    readonly property int s1: 4
    readonly property int s2: 8
    readonly property int s3: 12
    readonly property int s4: 16
    readonly property int s5: 24
    readonly property int s6: 32
    readonly property int radiusS: 6
    readonly property int radiusM: 10
    readonly property int radiusL: 16
    readonly property int radiusPill: 999
    readonly property int control: 40
    readonly property int iconSize: 20
    readonly property int avatarSize: 44
    readonly property int sidebarWidth: 340
    readonly property int railWidth: 84
    readonly property int railCompactWidth: 60
    readonly property int settingsWidth: 860
    readonly property int narrowBelow: 760
    readonly property int bubbleMax: 520
    readonly property int dialogWidth: 440

    // Type sizes (px)
    readonly property int fontSmall: 12
    readonly property int fontBody: 15
    readonly property int fontLarge: 18
    readonly property int fontTitle: 24
    readonly property int fontCode: 40
}
