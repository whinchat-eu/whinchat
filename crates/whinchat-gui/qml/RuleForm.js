.pragma library

// The form of a rule (RuleEditor.qml) and its conversion to and from the JSON the core takes
// (docs/scheduling-rules.md): pure functions, tested in tst_rules.qml. The core checks the rule
// again; these functions only give the form useful messages. The limits are the core's.

const MAX_CONDITIONS = 5
const MAX_VALUES = 10
const MAX_VALUE_CHARS = 100
const FIELDS = ["account", "sender", "conversation", "keyword"]
const ACTIONS = ["mute", "bookmark", "area", "low_priority", "no_notification", "never_mute"]

// The operations a field offers; the first is the default.
function ops(field) {
    if (field === "account")
        return ["is"]
    if (field === "keyword")
        return ["word", "contains"]
    return ["contains", "is"]
}

function blankCondition(field) {
    return { field: field || "keyword", op: ops(field || "keyword")[0], values: [] }
}

// A new rule: one empty keyword condition, no action.
function blank() {
    return { id: "", name: "", enabled: true, match: "all", conditions: [blankCondition("keyword")], actions: [], stop: false }
}

// "a, b ,c" gives ["a", "b", "c"]; empty parts and repeats go.
function splitValues(text) {
    const out = []
    for (const part of String(text).split(",")) {
        const v = part.trim()
        if (v !== "" && out.indexOf(v) < 0)
            out.push(v)
    }
    return out
}

// The text key part of an action type: `low_priority` is `low-priority` in the locale files.
function keyOf(type) {
    return String(type).replace(/_/g, "-")
}

function hasAction(rule, type) {
    return rule.actions.some(a => a.type === type)
}

// Switches an action on or off; `area` is the id of the area for the `area` action.
function withAction(rule, type, on, area) {
    const r = JSON.parse(JSON.stringify(rule))
    r.actions = r.actions.filter(a => a.type !== type)
    if (on)
        r.actions.push(type === "area" ? { type: "area", area: area || "" } : { type: type })
    return r
}

// "" when the form can be saved, else "conditions", "values", "long" or "actions".
function validate(rule) {
    if (rule.conditions.length === 0 || rule.conditions.length > MAX_CONDITIONS)
        return "conditions"
    for (const c of rule.conditions) {
        if (c.values.length === 0 || c.values.length > MAX_VALUES)
            return "values"
        for (const v of c.values)
            if (v.length > MAX_VALUE_CHARS)
                return "long"
    }
    if (rule.actions.length === 0 || rule.actions.some(a => a.type === "area" && !a.area))
        return "actions"
    return ""
}

// The JSON of the rule as the core reads it (the editor keeps the same shape); a new rule has no
// id yet, the core gives it one.
function toJson(rule) {
    const o = {
        name: String(rule.name).trim(), enabled: rule.enabled, match: rule.match,
        conditions: rule.conditions.map(c => ({ field: c.field, op: c.op, values: c.values })),
        actions: rule.actions, stop: rule.stop
    }
    if (rule.id !== "")
        o.id = rule.id
    return JSON.stringify(o)
}

// What the page shows of a rule: the conditions and the actions as words. `tr(key)` translates.
function describe(rule, tr) {
    const joiner = " " + tr(rule.match === "any" ? "rules-or" : "rules-and") + " "
    const cond = rule.conditions.map(c => tr("rules-field-" + c.field) + " " + tr("rules-op-" + c.op) + " "
        + c.values.map(v => "\u201c" + v + "\u201d").join(" / ")).join(joiner)
    const act = rule.actions.map(a => tr("rules-action-" + keyOf(a.type))).join(", ")
    return { conditions: cond, actions: act }
}
