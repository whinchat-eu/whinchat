import QtQuick
import QtQuick.Layouts
import eu.whinchat.app
import "PgpUtil.js" as PgpUtil

// A different key appeared for an address whose key was pinned. Nothing is encrypted to that
// address until the person decides; both fingerprints are shown side by side.
AppDialog {
    id: root
    // One entry of `pending` of the view: {email, old: [key], new: key}.
    property var change: null
    signal decided

    title: App.tr("pgp-change-title", App.revision)
    preferredWidth: Theme.px(560)

    function decide(how) {
        Pgp.resolve(change.new.fingerprint, how)
        close()
        decided()
    }

    Txt {
        text: App.trArgs("pgp-change-text", JSON.stringify({ email: root.change ? root.change.email : "" }), App.revision)
        color: Theme.warn
        font.bold: true
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
    }
    Txt {
        text: App.tr("pgp-change-advice", App.revision)
        Layout.fillWidth: true
    }
    Repeater {
        model: root.change ? root.change.old : []
        delegate: ColumnLayout {
            required property var modelData
            Layout.fillWidth: true
            spacing: 2
            Txt {
                text: App.tr("pgp-change-old", App.revision)
                font.bold: true
            }
            Txt {
                text: PgpUtil.spaced(modelData.fingerprint)
                font.family: "monospace"
                Layout.fillWidth: true
                Accessible.name: App.tr("pgp-change-old", App.revision) + " " + text
            }
        }
    }
    ColumnLayout {
        Layout.fillWidth: true
        spacing: 2
        Txt {
            text: App.tr("pgp-change-new", App.revision)
            font.bold: true
        }
        Txt {
            text: root.change ? PgpUtil.spaced(root.change.new.fingerprint) : ""
            font.family: "monospace"
            color: Theme.warn
            Layout.fillWidth: true
            Accessible.name: App.tr("pgp-change-new", App.revision) + " " + text
        }
        Txt {
            text: root.change ? root.change.new.algorithm : ""
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
        }
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        spacing: Theme.s2
        AppButton {
            text: App.tr("pgp-change-later", App.revision)
            onClicked: root.close()
        }
        Item { Layout.fillWidth: true }
        AppButton {
            text: App.tr("pgp-change-keep-both", App.revision)
            onClicked: root.decide("keep-both")
        }
        AppButton {
            text: App.tr("pgp-change-replace", App.revision)
            onClicked: root.decide("replace")
        }
        AppButton {
            kind: "primary"
            text: App.tr("pgp-change-reject", App.revision)
            onClicked: root.decide("reject")
        }
    }
}
