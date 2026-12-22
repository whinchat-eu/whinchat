import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// The memory the key of an encrypted file needs, when an import must ask for it (`mib` > 0: more
// than 256 MiB) or refuses the file (`mib` < 0: more than 1 GiB). Whinchat's own files need at
// most 256 MiB and never show this. `agreed` is the answer; `ok` whether the file may be opened.
// The core checks the limits again.
ColumnLayout {
    id: root
    property int mib: 0
    property bool agreed: false
    readonly property bool ok: mib === 0 || (mib > 0 && agreed)
    visible: mib !== 0
    spacing: Theme.s1
    Layout.fillWidth: true
    onMibChanged: agreed = false

    Txt {
        objectName: "costText"
        text: root.mib < 0 ? App.tr("import-cost-refused", App.revision)
            : App.trArgs("import-cost-ask", JSON.stringify({ mib: root.mib }), App.revision)
        color: Theme.warn
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
    }
    SwitchRow {
        objectName: "costAllow"
        visible: root.mib > 0
        label: App.tr("import-cost-allow", App.revision)
        value: root.agreed
        onToggledTo: on => root.agreed = on
        Layout.fillWidth: true
    }
}
