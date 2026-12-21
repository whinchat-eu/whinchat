import QtQuick
import QtQuick.Layouts
import eu.whinchat.app
import "AiLang.js" as AiLang

// The translation of one message, below the original (which stays). `entry` is the object of
// `Ai.translationsJson` for the message: pending, done (with the text), an error, or "needs-source"
// (the language could not be detected: one button per language that has a model). Plain text only.
// Kept in memory; the "Hide" button forgets it.
Column {
    id: root
    objectName: "translationNote"
    property var entry: null
    property color fg: Theme.text
    property color fgMuted: Theme.muted
    property color panelColor: Theme.hover
    property real maxWidth: 320
    signal sourcePicked(string source)
    signal hideRequested

    visible: entry !== null && entry !== undefined
    height: visible ? implicitHeight : 0
    spacing: 2
    readonly property string kind: entry ? String(entry.state) : ""
    readonly property real wanted: Math.min(maxWidth, Math.max(head.implicitWidth, bodyText.implicitWidth, hint.implicitWidth) + 2 * Theme.s2)

    function lang(code) {
        return AiLang.name(App.tr, App.revision, code)
    }

    Rectangle {
        width: Math.min(root.maxWidth, Math.max(col.implicitWidth, 120) + 2 * Theme.s2)
        height: col.implicitHeight + Theme.s2
        radius: Theme.radiusS
        color: root.panelColor
        Rectangle {
            width: 3
            height: parent.height
            radius: 1
            color: Theme.accent
        }
        Column {
            id: col
            x: Theme.s2 + 3
            y: Theme.s1
            width: parent.width - 2 * Theme.s2 - 3
            spacing: 2
            Txt {
                id: head
                width: parent.width
                text: root.kind === "done"
                    ? App.trArgs("ai-translated-note", JSON.stringify({ from: root.lang(root.entry.from), to: root.lang(root.entry.to) }), App.revision)
                    : root.kind === "pending" ? App.tr("ai-translation-pending", App.revision) : App.tr("ai-translation-title", App.revision)
                color: root.fgMuted
                font.pixelSize: Theme.fontSmall
                font.italic: true
            }
            Txt {
                id: bodyText
                objectName: "translationText"
                visible: root.kind === "done" || root.kind === "error"
                width: parent.width
                textFormat: Text.PlainText
                text: root.kind === "done" ? String(root.entry.text) : root.kind === "error" ? App.tr("ai-error-" + root.entry.error, App.revision) : ""
                color: root.kind === "error" ? Theme.warn : root.fg
                Accessible.role: Accessible.StaticText
            }
            Txt {
                id: hint
                visible: root.kind === "needs-source"
                width: parent.width
                text: App.tr(root.entry && root.entry.sources && root.entry.sources.length > 0 ? "ai-needs-source" : "ai-needs-source-none", App.revision)
                color: root.fg
            }
            Flow {
                visible: root.kind === "needs-source"
                width: parent.width
                spacing: Theme.s1
                Repeater {
                    model: root.kind === "needs-source" ? root.entry.sources : []
                    delegate: AppButton {
                        required property string modelData
                        objectName: "source-" + modelData
                        text: root.lang(modelData)
                        onClicked: root.sourcePicked(modelData)
                    }
                }
            }
            AppButton {
                objectName: "hideTranslation"
                visible: root.kind !== "pending"
                kind: "ghost"
                text: App.tr("ai-translation-hide", App.revision)
                onClicked: root.hideRequested()
            }
        }
    }
}
