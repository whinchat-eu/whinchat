import QtQuick
import QtQuick.Controls.Basic
import eu.whinchat.app

// The formatting bar above the composer. A button shows only for what the conversation's service
// can show (`richText`, an entry of `Messaging.capsJson`); the composer does the editing and listens
// to `action`, `colorPicked` and `previewToggled`. Buttons are in the tab order, Escape closes the
// colour list. The palette is the fixed one of docs/formatting.md.
Rectangle {
    id: root
    objectName: "formatBar"
    // What the service shows: {bold, italic, underline, strike, code, codeBlock, quote, lists, links, color, headings}.
    property var richText: ({})
    property bool previewOn: false
    property bool usable: true
    // The names and colours of the palette.
    readonly property var swatches: [
        { name: "red", hex: "#d13438" }, { name: "orange", hex: "#ca5010" }, { name: "green", hex: "#107c10" },
        { name: "teal", hex: "#038387" }, { name: "blue", hex: "#0063b1" }, { name: "purple", hex: "#8764b8" },
        { name: "pink", hex: "#c239b3" }, { name: "gray", hex: "#69797e" }
    ]
    // The kinds with a button now, in order (also what the tests look at).
    readonly property var kinds: {
        const r = root.richText || ({})
        const out = []
        if (r.bold) out.push("bold")
        if (r.italic) out.push("italic")
        if (r.underline) out.push("underline")
        if (r.strike) out.push("strike")
        if (r.code) out.push("code")
        if (r.codeBlock) out.push("codeBlock")
        if (r.quote) out.push("quote")
        if (r.lists) { out.push("bullets"); out.push("numbers") }
        if (r.headings) out.push("heading")
        if (r.links) out.push("link")
        if (r.color) out.push("color")
        return out
    }
    readonly property alias flow: flow
    signal action(string kind)
    signal colorPicked(string name)
    signal previewToggled

    function button(kind) {
        for (let i = 0; i < flow.children.length; i++)
            if (flow.children[i].objectName === "fmt-" + kind)
                return flow.children[i]
        return null
    }

    // The swatch of a palette colour in the colour list (also what the tests click).
    function swatch(name) {
        const items = colorList.contentItem ? colorList.contentItem.children : []
        for (let i = 0; i < items.length; i++)
            if (items[i].objectName === "fmt-color-" + name)
                return items[i]
        return null
    }

    color: Theme.panel
    implicitHeight: flow.implicitHeight + Theme.s1
    Accessible.role: Accessible.ToolBar
    Accessible.name: App.tr("format-bar", App.revision)

    Flow {
        id: flow
        x: Theme.s3
        y: Theme.s1 / 2
        width: parent.width - 2 * Theme.s3
        spacing: Theme.s1

        Repeater {
            model: root.kinds
            FormatButton {
                id: btn
                required property string modelData
                objectName: "fmt-" + modelData
                enabled: root.usable
                label: ({ bold: "B", italic: "I", underline: "U", strike: "S", code: "<>", codeBlock: "{}",
                          quote: "\u201D", bullets: "\u2022", numbers: "1.", heading: "H", link: App.tr("format-link", App.revision), color: "A" })[modelData]
                tip: App.tr("format-" + modelData.replace(/([A-Z])/g, "-$1").toLowerCase(), App.revision)
                markBold: modelData === "bold" || modelData === "heading"
                markItalic: modelData === "italic"
                markUnderline: modelData === "underline"
                markStrike: modelData === "strike"
                mono: modelData === "code" || modelData === "codeBlock"
                labelColor: modelData === "color" ? root.swatches[0].hex : Theme.text
                onClicked: modelData === "color" ? colorList.open() : root.action(modelData)
            }
        }
        FormatButton {
            objectName: "fmt-preview"
            label: App.tr("format-preview", App.revision)
            tip: App.tr("format-preview-tip", App.revision)
            checkable: true
            checked: root.previewOn
            onClicked: root.previewToggled()
        }
    }

    Popup {
        id: colorList
        objectName: "fmt-colors"
        parent: Overlay.overlay
        padding: Theme.s2
        focus: true
        closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutside
        onAboutToShow: {
            const b = root.button("color")
            if (!b || !Overlay.overlay)
                return
            const p = b.mapToItem(Overlay.overlay, 0, 0)
            x = Math.max(Theme.s2, Math.min(p.x, Overlay.overlay.width - width - Theme.s2))
            y = Math.max(Theme.s2, p.y - height - Theme.s1)
        }
        background: Rectangle {
            radius: Theme.radiusM
            color: Theme.panel
            border.color: Theme.line
        }
        contentItem: Row {
            spacing: Theme.s1
            Accessible.role: Accessible.List
            Accessible.name: App.tr("format-color", App.revision)
            Repeater {
                model: root.swatches
                Button {
                    id: swatch
                    required property var modelData
                    objectName: "fmt-color-" + modelData.name
                    implicitWidth: Theme.control
                    implicitHeight: Theme.control
                    focusPolicy: Qt.StrongFocus
                    hoverEnabled: true
                    Keys.onReturnPressed: clicked()
                    Keys.onEnterPressed: clicked()
                    Accessible.name: App.tr("format-color-" + modelData.name, App.revision)
                    Accessible.role: Accessible.Button
                    ToolTip.text: Accessible.name
                    ToolTip.visible: hovered || visualFocus
                    ToolTip.delay: 400
                    background: Rectangle {
                        radius: Theme.radiusM
                        color: "transparent"
                        border.width: swatch.visualFocus ? 3 : swatch.hovered ? 2 : 1
                        border.color: swatch.visualFocus ? Theme.focus : Theme.outline
                    }
                    contentItem: Item {
                        Rectangle {
                            anchors.centerIn: parent
                            width: Theme.px(18)
                            height: width
                            radius: width / 2
                            color: swatch.modelData.hex
                        }
                    }
                    onClicked: {
                        colorList.close()
                        root.colorPicked(modelData.name)
                    }
                }
            }
        }
    }
}
