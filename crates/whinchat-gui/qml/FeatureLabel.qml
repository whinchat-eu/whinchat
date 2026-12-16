import QtQuick
import eu.whinchat.app

// The name of a data-sheet feature (`feature-<key>`); an unknown key is shown as it is.
Txt {
    id: root
    property string feature
    readonly property string translated: App.tr("feature-" + feature, App.revision)

    text: translated === "feature-" + feature ? feature : translated
}
