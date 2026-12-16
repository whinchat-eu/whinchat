import QtQuick
import eu.whinchat.app

// Text with the theme font and colour.
Text {
    color: Theme.text
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontBody
    wrapMode: Text.Wrap
    textFormat: Text.PlainText
}
