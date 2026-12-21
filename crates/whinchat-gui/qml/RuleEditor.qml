import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import eu.whinchat.app
import "RuleForm.js" as F

// The form of one rule: "if <conditions> then <actions>". It sends the rule to the core with
// Save; "Test" asks which of the recent messages (kept in memory only) it would catch, and
// changes nothing. Rules are local; nothing here leaves the computer.
AppDialog {
    id: root
    // The rule being edited, in the shape of Rules.rulesJson; changed in place (the fields write
    // into it), `stamp` tells the bindings.
    property var rule: F.blank()
    property int stamp: 0
    property int conditionCount: 1
    // "", "conditions", "values", "long" or "actions": what is wrong with the form.
    property string error: ""
    readonly property bool isNew: rule.id === ""
    readonly property alias nameInput: nameField
    readonly property alias saveButton: save
    readonly property var testResult: Util.parseObject(Rules.testJson)

    title: App.tr(isNew ? "rules-editor-new" : "rules-editor-change", App.revision)
    preferredWidth: Theme.px(600)

    function startNew() {
        rule = F.blank()
        begin()
    }
    function startEdit(r) {
        rule = JSON.parse(JSON.stringify(r))
        begin()
    }
    function begin() {
        error = ""
        conditionCount = rule.conditions.length
        nameField.text = rule.name
        stamp += 1
        Rules.clearStatus()
        open()
    }
    function touch() {
        stamp += 1
    }
    function addCondition() {
        if (rule.conditions.length >= F.MAX_CONDITIONS)
            return
        rule.conditions.push(F.blankCondition("keyword"))
        conditionCount = rule.conditions.length
        touch()
    }
    function removeCondition(i) {
        if (rule.conditions.length <= 1)
            return
        rule.conditions.splice(i, 1)
        conditionCount = rule.conditions.length
        touch()
    }
    function setField(i, field) {
        const c = rule.conditions[i]
        c.field = field
        c.op = F.ops(field)[0]
        c.values = []
        touch()
    }
    function setOp(i, op) {
        rule.conditions[i].op = op
        touch()
    }
    function toggleAccount(i, id) {
        const v = rule.conditions[i].values
        const at = v.indexOf(id)
        if (at >= 0)
            v.splice(at, 1)
        else if (v.length < F.MAX_VALUES)
            v.push(id)
        touch()
    }
    function setAction(type, on, area) {
        rule = F.withAction(rule, type, on, area)
        touch()
    }
    function submit() {
        rule.name = nameField.text
        error = F.validate(rule)
        if (error !== "")
            return
        Rules.save(F.toJson(rule))
        close()
    }
    function test() {
        rule.name = nameField.text
        error = F.validate(rule)
        if (error !== "" && error !== "actions")
            return
        // The test only looks at the conditions; the core wants an action, so it gets a harmless one.
        const probe = JSON.parse(JSON.stringify(rule))
        if (probe.actions.length === 0)
            probe.actions = [{ type: "mute" }]
        Rules.test(F.toJson(probe))
    }

    Txt {
        text: App.tr("rules-name", App.revision)
        color: Theme.muted
        font.pixelSize: Theme.fontSmall
    }
    InputField {
        id: nameField
        Layout.fillWidth: true
        maximumLength: 60
        placeholderText: App.tr("rules-name-hint", App.revision)
        Accessible.name: App.tr("rules-name", App.revision)
    }
    Txt {
        text: App.tr("rules-if", App.revision)
        font.bold: true
    }
    Flow {
        Layout.fillWidth: true
        spacing: Theme.s2
        visible: root.conditionCount > 1
        Accessible.role: Accessible.RadioButton
        ChoiceButton {
            objectName: "matchAll"
            label: App.tr("rules-match-all", App.revision)
            on: { root.stamp; return root.rule.match === "all" }
            onClicked: { root.rule.match = "all"; root.touch() }
        }
        ChoiceButton {
            objectName: "matchAny"
            label: App.tr("rules-match-any", App.revision)
            on: { root.stamp; return root.rule.match === "any" }
            onClicked: { root.rule.match = "any"; root.touch() }
        }
    }
    Repeater {
        model: root.conditionCount
        delegate: Rectangle {
            id: cond
            required property int index
            // A copy: the form changes the rule in place, and a binding only sees a new object.
            readonly property var c: { root.stamp; return JSON.parse(JSON.stringify(root.rule.conditions[index] || F.blankCondition("keyword"))) }
            objectName: "condition-" + index
            Layout.fillWidth: true
            implicitHeight: ccol.implicitHeight + 2 * Theme.s3
            radius: Theme.radiusM
            color: Theme.card
            border.color: Theme.line
            ColumnLayout {
                id: ccol
                anchors.fill: parent
                anchors.margins: Theme.s3
                spacing: Theme.s2
                RowLayout {
                    Layout.fillWidth: true
                    Flow {
                        Layout.fillWidth: true
                        spacing: Theme.s2
                        Repeater {
                            model: F.FIELDS
                            delegate: ChoiceButton {
                                required property string modelData
                                objectName: "field-" + modelData
                                label: App.tr("rules-field-" + modelData, App.revision)
                                on: cond.c.field === modelData
                                onClicked: root.setField(cond.index, modelData)
                            }
                        }
                    }
                    IconButton {
                        visible: root.conditionCount > 1
                        glyph: "trash"
                        tip: App.tr("rules-condition-remove", App.revision)
                        onClicked: root.removeCondition(cond.index)
                    }
                }
                Flow {
                    visible: cond.c.field !== "account"
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    Repeater {
                        model: F.ops(cond.c.field)
                        delegate: ChoiceButton {
                            required property string modelData
                            objectName: "op-" + modelData
                            label: App.tr("rules-op-" + modelData, App.revision)
                            on: cond.c.op === modelData
                            onClicked: root.setOp(cond.index, modelData)
                        }
                    }
                }
                Flow {
                    visible: cond.c.field === "account"
                    Layout.fillWidth: true
                    spacing: Theme.s2
                    Repeater {
                        model: AccountsModel
                        delegate: ChoiceButton {
                            required property var model
                            objectName: "account-" + model.accountId
                            label: model.abbr + "  " + model.label
                            on: cond.c.values.indexOf(model.accountId) >= 0
                            Accessible.name: model.label
                            onClicked: root.toggleAccount(cond.index, model.accountId)
                        }
                    }
                }
                InputField {
                    objectName: "values-" + cond.index
                    visible: cond.c.field !== "account"
                    Layout.fillWidth: true
                    maximumLength: 600
                    placeholderText: App.tr("rules-values-hint-" + cond.c.field, App.revision)
                    Accessible.name: App.tr("rules-values", App.revision)
                    text: cond.c.values.join(", ")
                    onTextEdited: { root.rule.conditions[cond.index].values = F.splitValues(text) }
                }
            }
        }
    }
    AppButton {
        objectName: "addCondition"
        visible: root.conditionCount < F.MAX_CONDITIONS
        glyph: "plus"
        text: App.tr("rules-condition-add", App.revision)
        onClicked: root.addCondition()
    }
    Txt {
        text: App.tr("rules-then", App.revision)
        font.bold: true
    }
    Repeater {
        model: F.ACTIONS.filter(a => a !== "area")
        delegate: SwitchRow {
            required property string modelData
            objectName: "action-" + modelData
            Layout.fillWidth: true
            label: App.tr("rules-action-" + F.keyOf(modelData), App.revision)
            hint: App.tr("rules-action-hint-" + F.keyOf(modelData), App.revision)
            value: { root.stamp; return F.hasAction(root.rule, modelData) }
            onToggledTo: on => root.setAction(modelData, on, "")
        }
    }
    SwitchRow {
        id: areaSwitch
        objectName: "action-area"
        Layout.fillWidth: true
        label: App.tr("rules-action-area", App.revision)
        hint: App.tr("rules-action-hint-area", App.revision)
        value: { root.stamp; return F.hasAction(root.rule, "area") }
        onToggledTo: on => root.setAction("area", on, on && areaChoices.count > 0 ? String(AreasModel.idAt(0)) : "")
    }
    Flow {
        visible: areaSwitch.value
        Layout.fillWidth: true
        spacing: Theme.s2
        Repeater {
            id: areaChoices
            model: AreasModel
            delegate: ChoiceButton {
                required property var model
                objectName: "area-" + model.areaId
                label: model.name
                on: {
                    root.stamp
                    const a = root.rule.actions.find(x => x.type === "area")
                    return a !== undefined && a.area === model.areaId
                }
                onClicked: root.setAction("area", true, model.areaId)
            }
        }
    }
    SwitchRow {
        objectName: "stop"
        Layout.fillWidth: true
        label: App.tr("rules-stop", App.revision)
        hint: App.tr("rules-stop-hint", App.revision)
        value: { root.stamp; return root.rule.stop }
        onToggledTo: on => { root.rule.stop = on; root.touch() }
    }
    Txt {
        objectName: "formError"
        visible: root.error !== ""
        text: root.error === "" ? "" : App.tr("rules-form-error-" + root.error, App.revision)
        color: Theme.danger
        Layout.fillWidth: true
        Accessible.role: Accessible.AlertMessage
        Accessible.name: text
    }
    Txt {
        objectName: "testResult"
        visible: root.testResult !== null
        text: {
            const t = root.testResult
            if (t === null)
                return ""
            if (t.ok !== true)
                return App.tr("rules-test-error", App.revision)
            return App.trArgs("rules-test-result", JSON.stringify({ n: t.matches.length, checked: t.checked }), App.revision)
        }
        font.bold: true
        Layout.fillWidth: true
    }
    Repeater {
        model: root.testResult !== null && root.testResult.ok === true ? root.testResult.matches.slice(0, 5) : []
        delegate: Txt {
            required property var modelData
            objectName: "testMatch"
            text: modelData.sender + " \u2014 " + modelData.title + ": " + Util.shortText(modelData.text, 80)
            color: Theme.muted
            font.pixelSize: Theme.fontSmall
            Layout.fillWidth: true
            elide: Text.ElideRight
            wrapMode: Text.NoWrap
        }
    }
    RowLayout {
        Layout.fillWidth: true
        Layout.topMargin: Theme.s2
        spacing: Theme.s2
        AppButton {
            objectName: "test"
            text: App.tr("rules-test", App.revision)
            onClicked: root.test()
        }
        Item { Layout.fillWidth: true }
        AppButton {
            text: App.tr("dialog-cancel", App.revision)
            onClicked: root.close()
        }
        AppButton {
            id: save
            kind: "primary"
            text: App.tr("rules-save", App.revision)
            onClicked: root.submit()
        }
    }
}
