import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app

// What protects a connection, in plain words, from the `securityDetails` payload.
// It shows what was negotiated and nothing else: a missing value reads "Unknown".
AppDialog {
    id: root
    property string subject
    property var details: null
    readonly property string level: details && details.level ? details.level : "unknown"
    readonly property var sections: build(details)
    readonly property var verifKey: ({ notApplicable: "not-applicable", unverified: "unverified", verified: "verified" })

    function show(accountId, convId, subjectText) {
        subject = subjectText || ""
        details = Util.parseObject(App.securityDetails(accountId, convId || ""))
        open()
    }

    function tr(key) {
        return App.tr(key, App.revision)
    }
    function yesNo(v) {
        return v === true ? tr("security-yes") : v === false ? tr("security-no") : tr("security-unknown")
    }
    function orUnknown(v) {
        return v ? String(v) : tr("security-unknown")
    }

    // [{title, note, rows: [{label, value}]}]
    function build(d) {
        if (!d)
            return []
        if (!d.known)
            return [{ title: "", note: tr("security-not-reported"), rows: [] }]
        const out = []
        const tp = d.transport
        if (tp) {
            const rows = []
            if (tp.secure) {
                rows.push({ label: tr("security-tls-version"), value: orUnknown(tp.tlsVersion) })
                rows.push({ label: tr("security-key-exchange"), value: orUnknown(tp.keyExchange) })
                rows.push({ label: tr("security-post-quantum"), value: yesNo(tp.postQuantum) })
            }
            if (tp.host)
                rows.push({ label: tr("security-host"), value: tp.host })
            out.push({ title: tr("security-transport"), rows: rows,
                       note: tp.secure ? tr("security-transport-secure") : tr("security-transport-insecure") })
        }
        const e = d.e2e
        if (e) {
            const rows = [{ label: tr("security-e2e-enabled"), value: yesNo(e.enabled) }]
            if (e.enabled) {
                rows.push({ label: tr("security-e2e-method"), value: orUnknown(e.method) })
                rows.push({ label: tr("security-post-quantum"), value: yesNo(e.postQuantum) })
                rows.push({ label: tr("security-verification"), value: tr("security-verification-" + (verifKey[e.verification] || "unknown")) })
            }
            out.push({ title: tr("security-e2e"), rows: rows,
                       note: e.enabled ? "" : d.transport && d.transport.secure ? tr("security-e2e-off") : tr("security-e2e-off-plain") })
        }
        const nw = d.network
        if (nw && (nw.ownAuthorities > 0 || (nw.proxy && nw.proxy !== "off"))) {
            const rows = []
            if (nw.ownAuthorities > 0)
                rows.push({ label: tr("security-own-authorities"), value: String(nw.ownAuthorities) })
            if (nw.proxy && nw.proxy !== "off")
                rows.push({ label: tr("security-proxy"), value: tr("security-proxy-" + nw.proxy) })
            out.push({ title: tr("security-network"), rows: rows, note: tr("security-network-note") })
        }
        if (d.policy && d.policy.allowUnprotected)
            out.push({ title: tr("security-policy"), rows: [], note: tr("security-policy-allowed") })
        return out
    }

    title: tr("security-title")
    preferredWidth: Theme.px(540)

    RowLayout {
        spacing: Theme.s3
        Layout.fillWidth: true
        SecurityIcon {
            level: root.level
            size: Theme.px(40)
            interactive: false
        }
        ColumnLayout {
            spacing: 2
            Layout.fillWidth: true
            Txt {
                text: App.tr("level-" + root.level, App.revision)
                font.bold: true
                font.pixelSize: Theme.fontLarge
                color: Theme.levelColor(root.level, false)
                Layout.fillWidth: true
            }
            Txt {
                text: App.tr("level-" + root.level + "-hint", App.revision)
                color: Theme.muted
                Layout.fillWidth: true
            }
            Txt {
                visible: root.subject !== ""
                text: root.subject
                font.pixelSize: Theme.fontSmall
                color: Theme.muted
                Layout.fillWidth: true
            }
        }
    }
    Repeater {
        model: root.sections
        delegate: ColumnLayout {
            id: section
            required property var modelData
            Layout.fillWidth: true
            spacing: Theme.s2
            Rectangle {
                Layout.fillWidth: true
                Layout.preferredHeight: 1
                color: Theme.line
            }
            Txt {
                visible: section.modelData.title !== ""
                text: section.modelData.title
                font.bold: true
                Layout.fillWidth: true
                Accessible.role: Accessible.Heading
            }
            Txt {
                visible: section.modelData.note !== ""
                text: section.modelData.note
                Layout.fillWidth: true
            }
            Repeater {
                model: section.modelData.rows
                delegate: RowLayout {
                    id: detail
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: Theme.s3
                    Accessible.role: Accessible.StaticText
                    Accessible.name: modelData.label + ": " + modelData.value
                    Txt {
                        text: detail.modelData.label
                        color: Theme.muted
                        Layout.preferredWidth: Theme.px(190)
                        Layout.alignment: Qt.AlignTop
                    }
                    Txt {
                        text: detail.modelData.value
                        font.bold: true
                        Layout.fillWidth: true
                    }
                }
            }
        }
    }
}
