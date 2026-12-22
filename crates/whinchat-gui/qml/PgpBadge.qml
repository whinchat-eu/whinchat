import QtQuick
import QtQuick.Layouts
import eu.whinchat.app

// What a message with an OpenPGP block shows: whether it was read, who signed it and what
// that means, one honest line. The shield is the reserved one: it shows only for a message
// that was signed by a key whose fingerprint the person verified. `pgp` is the object of the
// role `pgpJson`.
Column {
    id: root
    property var pgp: null
    property color fg: Theme.text
    property color fgMuted: Theme.muted
    // A message of a Whinchat-to-Whinchat (MLS) session: `{mls: text|note|warn|hint|plain}`;
    // `plain` is a plain text that came while the session was active (not end-to-end encrypted).
    readonly property string mls: pgp && pgp.mls ? pgp.mls : ""
    readonly property string state: mls !== "" ? "mls" : (pgp ? pgp.state : "")
    readonly property var sig: pgp && pgp.signature ? pgp.signature : ({ state: "none" })
    readonly property bool verified: state === "done" && sig.state === "good" && sig.verified === true
    readonly property bool warn: mls === "warn" || mls === "plain" || state === "invalid" || state === "no-key" || state === "too-large"
        || state === "not-text" || state === "multiple" || (state === "done" && ["bad", "weak", "expired", "revoked"].indexOf(sig.state) >= 0)
    readonly property string label: {
        if (mls !== "")
            return App.tr("mls-badge-" + mls, App.revision)
        if (state === "done") {
            if (sig.state === "good")
                return App.tr(verified ? "pgp-badge-signed-verified" : "pgp-badge-signed", App.revision)
            return App.tr("pgp-badge-sig-" + sig.state, App.revision)
        }
        return App.tr("pgp-badge-" + state, App.revision)
    }
    readonly property string icon: warn ? "warning-circle" : verified ? "shield-check" : state === "pending" ? "clock" : "shield"
    visible: pgp !== null && state !== ""
    spacing: 2

    Row {
        spacing: Theme.s1
        Icon {
            name: root.icon
            size: Theme.px(14)
            color: root.warn ? Theme.warn : root.verified ? Theme.success : root.fgMuted
            anchors.verticalCenter: parent.verticalCenter
        }
        Txt {
            id: line
            objectName: "pgpBadgeLine"
            text: root.label
            color: root.warn ? Theme.warn : root.fgMuted
            font.pixelSize: Theme.fontSmall
            font.bold: true
            width: Math.min(implicitWidth, root.width > 0 ? root.width - Theme.px(18) : implicitWidth)
            Accessible.role: Accessible.StaticText
            Accessible.name: root.label
        }
    }
    Txt {
        visible: root.pgp !== null && root.pgp.outside === true
        text: App.tr("pgp-badge-outside", App.revision)
        color: Theme.warn
        font.pixelSize: Theme.fontSmall
        width: parent.width
    }
    Txt {
        visible: root.state === "done" && root.sig.state === "unknown-key"
        text: App.trArgs("pgp-badge-key-id", JSON.stringify({ id: root.sig.key_id || "" }), App.revision)
        color: root.fgMuted
        font.pixelSize: Theme.fontSmall
    }
    AppButton {
        visible: root.state === "locked"
        text: App.tr("pgp-unlock", App.revision)
        onClicked: secretLoader.item ? secretLoader.item.ask(root.pgp.fingerprint, root.pgp.kind, root.pgp.wrong === true) : (secretLoader.active = true)
    }
    AppButton {
        visible: root.state === "token"
        text: App.tr("pgp-read-with-token", App.revision)
        onClicked: Pgp.useToken(root.pgp.hash)
    }
    Loader {
        id: secretLoader
        active: false
        sourceComponent: PgpSecretDialog {}
        onLoaded: item.ask(root.pgp.fingerprint, root.pgp.kind, root.pgp.wrong === true)
    }
}
