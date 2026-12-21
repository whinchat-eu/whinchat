import QtQuick
import eu.whinchat.app

// The name of a data-sheet feature (`feature-<key>`); an unknown key is shown as it is.
Txt {
    id: root
    property string feature
    readonly property string translated: App.tr("feature-" + feature, App.revision)

    // A key may carry a detail after a colon ("plugins:name"): the translated label, then the detail.
    readonly property string base: feature.split(":")[0]
    readonly property string detail: feature.length > base.length ? feature.substring(base.length) : ""
    readonly property string baseTranslated: App.tr("feature-" + base, App.revision)

    text: translated === "feature-" + feature
          ? (baseTranslated === "feature-" + base ? feature : baseTranslated + detail)
          : translated
}
