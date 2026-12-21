pragma Singleton
import QtQuick
import "Themes.js" as Themes

// All colours, spacing, radii and type sizes live here and nowhere else.
// Main.qml binds `mode` to App.theme and `accentChoice` to App.accent (a singleton
// must not import its own module).
QtObject {
    id: root

    property string mode: "system"   // a theme id, or "system" for light or dark by the desktop
    property string accentChoice: ""   // the person's accent as #rrggbb; "" keeps the theme's own

    // The theme itself is data: a JSON text, schema in docs/themes.md. Main.qml hands over the
    // text of the chosen theme (App.themeJson(themeId)); it is parsed once per change.
    property string themeText: ""
    readonly property var builtinIds: ["light", "dark", "high-contrast-light", "high-contrast-dark",
        "solarized-light", "solarized-dark"]
    readonly property string themeId: mode === "system"
        ? (Qt.styleHints.colorScheme === Qt.ColorScheme.Dark ? "dark" : "light")
        : builtinIds.indexOf(mode) >= 0 ? mode : "light"
    readonly property var spec: Themes.parse(themeText)
    readonly property var resolved: Themes.resolve(spec, accentChoice)
    readonly property var c: resolved.colors
    readonly property bool dark: spec.dark
    // True for the AAA themes; they draw borders where others rely on colour steps.
    readonly property bool highContrast: spec.contrast === "aaa"
    // What the custom accent had to change (null without one), see Themes.deriveAccent.
    readonly property var accentInfo: resolved.info
    readonly property color baseAccent: Themes.resolve(spec, "").colors.accent

    // Fonts: Atkinson Hyperlegible (SIL OFL), bundled.
    property FontLoader fontRegular: FontLoader {
        source: Qt.resolvedUrl("assets/fonts/AtkinsonHyperlegible-Regular.ttf")
    }
    property FontLoader fontBold: FontLoader {
        source: Qt.resolvedUrl("assets/fonts/AtkinsonHyperlegible-Bold.ttf")
    }
    readonly property string fontFamily: fontRegular.name

    // Surfaces
    readonly property color canvas: c.canvas
    readonly property color panel: c.panel
    readonly property color card: c.card
    readonly property color line: c.line
    // Borders of inputs and buttons reach 3:1; `line` is for dividers only.
    readonly property color outline: c.outline
    readonly property color hover: c.hover
    readonly property color press: c.press
    readonly property color scrim: c.scrim

    // Text
    readonly property color text: c.text
    readonly property color muted: c.muted
    readonly property color link: c.link
    readonly property color focus: c.focus

    // Accent (buttons, links, selection) and its text colour
    readonly property color accent: c.accent
    readonly property color accentHover: c.accentHover
    readonly property color accentPress: c.accentPress
    readonly property color accentText: c.accentText

    // Message bubbles
    readonly property color bubbleOther: c.bubbleOther
    readonly property color bubbleOtherText: c.bubbleOtherText
    readonly property color bubbleOtherMuted: c.bubbleOtherMuted
    readonly property color bubbleOwn: c.bubbleOwn
    readonly property color bubbleOwnText: c.bubbleOwnText
    readonly property color bubbleOwnMuted: c.bubbleOwnMuted

    // Sidebar: night blue in the standard themes
    readonly property color sidebar: c.sidebar
    readonly property color sidebarHover: c.sidebarHover
    readonly property color sidebarSelected: c.sidebarSelected
    readonly property color sidebarField: c.sidebarField
    readonly property color sidebarOutline: c.sidebarOutline
    readonly property color sidebarLine: c.sidebarLine
    readonly property color sidebarText: c.sidebarText
    readonly property color sidebarMuted: c.sidebarMuted
    readonly property color sidebarFocus: c.sidebarFocus
    readonly property color rail: c.rail
    readonly property color dangerFill: c.dangerFill
    readonly property color dangerOn: c.dangerOn

    // Status
    readonly property color success: c.success
    readonly property color danger: c.danger
    readonly property color dangerBg: c.dangerBg
    readonly property color warn: c.warn
    readonly property color warnBg: c.warnBg

    // Presence dot colours; the dot also differs in shape, never colour alone.
    // `night` picks the variant for the sidebar.
    function presenceColor(name, night) {
        const s = night ? "Night" : ""
        switch (name) {
        case "available": return c["presenceAvailable" + s]
        case "busy":
        case "dnd": return c["presenceBusy" + s]
        case "away":
        case "brb": return c["presenceAway" + s]
        default: return c["presenceOther" + s]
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
    // unprotected). `night` picks the variant for the sidebar.
    function levelColor(level, night) {
        const s = night ? "Night" : ""
        switch (level) {
        case "unprotected": return c["levelUnprotected" + s]
        case "encrypted": return c["levelEncrypted" + s]
        case "e2e":
        case "quantum": return c["levelE2e" + s]
        default: return c["levelUnknown" + s]
        }
    }
    function levelIcon(level) {
        return level === "unprotected" || level === "encrypted" || level === "e2e" || level === "quantum"
            ? "security-" + level : "circle"
    }
    // Offered account colours: mid tones that stay readable on light and dark surfaces.
    readonly property var accountPalette: ["#3A6593", "#1E7D4F", "#C2570C", "#8A3B9E", "#B3261E",
        "#0E7C86", "#B8860B", "#5B5FC7", "#C0397A", "#5E6B7D"]
    // Avatar fills; the theme's avatarText reaches its contrast level on each.
    readonly property var avatarColors: spec.avatarColors
    readonly property color avatarText: c.avatarText

    // Size: one scale factor (the font size setting, 0.8 to 2.0) for all text and spacing. Every
    // size below derives from it; components use `Theme.px(n)` for sizes of their own.
    // Main.qml binds `scale` to App.fontScale and `compact` to App.compact.
    property real scale: 1.0
    property bool compact: false
    // The smallest size of a control that can be hit with a finger or a pointer.
    readonly property int touchMin: 32
    function px(n) { return Math.round(n * scale) }

    // Spacing, radii, sizes
    readonly property int s1: px(4)
    readonly property int s2: px(8)
    readonly property int s3: px(12)
    readonly property int s4: px(16)
    readonly property int s5: px(24)
    readonly property int s6: px(32)
    readonly property int radiusS: px(6)
    readonly property int radiusM: px(10)
    readonly property int radiusL: px(16)
    readonly property int radiusPill: 999
    readonly property int control: Math.max(touchMin, px(40))
    readonly property int iconSize: px(20)
    readonly property int avatarSize: px(44)
    readonly property int sidebarWidth: px(340)
    readonly property int railWidth: px(84)
    readonly property int railCompactWidth: px(60)
    readonly property int settingsWidth: px(860)
    readonly property int narrowBelow: px(760)
    // Below this width the split view gives way to the single view.
    readonly property int splitBelow: px(980)
    readonly property int bubbleMax: px(520)
    readonly property int dialogWidth: px(440)

    // The compact view: denser rows and messages, smaller avatars.
    readonly property int rowHeight: px(compact ? 52 : 68)
    readonly property int listAvatar: px(compact ? 32 : 44)
    readonly property int messageGap: px(compact ? 1 : 3)
    readonly property int bubblePad: px(compact ? 4 : 8)

    // Type sizes (px)
    readonly property int fontSmall: px(12)
    readonly property int fontBody: px(15)
    readonly property int fontLarge: px(18)
    readonly property int fontTitle: px(24)
    readonly property int fontCode: px(40)

    // Animations stay off when this is true (App.motionReduced); durations come from here.
    property bool reducedMotion: false
    function ms(n) { return reducedMotion ? 0 : n }
}
