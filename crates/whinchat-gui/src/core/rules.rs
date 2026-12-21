//! Rules: filters that act on incoming messages, on this side of the connection only.
//!
//! A rule says: if these conditions hold (account, sender, conversation, keyword), do these
//! things (mute, bookmark, move to an area, mark as low priority, no notification, never
//! mute). Rules are evaluated in order; a rule with `stop` ends the evaluation when it
//! matches. Nothing is ever sent to a server: a rule changes what this program shows.
//!
//! The rules file and the import are untrusted input. [`parse`] is strict: a version, a
//! closed set of field names, operations and actions, bounds on every list and string, no
//! regular expressions (a keyword is matched as a whole word or as a part, never as a
//! pattern), and a hard cap on the size of the text. Keys it does not know are ignored with
//! a warning. One flaw rejects the whole file with the number of the rule, so nothing is
//! half applied.
//!
//! Precedence (the same list is in `docs/scheduling-rules.md`):
//!
//! 1. `never_mute` beats `mute` and `no_notification` of any rule, and beats the mute of the
//!    conversation itself.
//! 2. `mute` and `no_notification` hold back the notification of the message; `mute` also
//!    mutes the conversation here (no unread number, no notification until it is switched
//!    off in the rules page).
//! 3. The first rule that names an area decides the area; later ones do not change it.
//! 4. The alarm mode and the focus profiles are separate features and decide after the
//!    rules: a message that a rule lets through can still be held back by a focus profile,
//!    and an alarm contact breaks through everything (see the module of the alarm).

use serde_json::{Map, Value, json};

/// The version of the file format.
pub const VERSION: u64 = 1;
pub const MAX_RULES: usize = 100;
pub const MAX_CONDITIONS: usize = 5;
pub const MAX_ACTIONS: usize = 6;
pub const MAX_VALUES: usize = 10;
pub const MAX_VALUE_CHARS: usize = 100;
pub const MAX_NAME_CHARS: usize = 60;
pub const MAX_ID_CHARS: usize = 40;
/// The largest rules text read (file or import).
pub const MAX_JSON_BYTES: usize = 256 * 1024;
/// The most text of a message looked at.
pub const MAX_TEXT_CHARS: usize = 4096;
/// The most warnings kept.
const MAX_WARNINGS: usize = 20;

/// What a condition looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Account,
    Sender,
    Conversation,
    Keyword,
}

impl Field {
    fn name(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Sender => "sender",
            Self::Conversation => "conversation",
            Self::Keyword => "keyword",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "account" => Self::Account,
            "sender" => Self::Sender,
            "conversation" => Self::Conversation,
            "keyword" => Self::Keyword,
            _ => return None,
        })
    }
}

/// How the value is compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// The whole name (or id) is equal.
    Is,
    /// A part of the name (an id must be equal).
    Contains,
    /// A whole word of the text (keywords only).
    Word,
}

impl Op {
    fn name(self) -> &'static str {
        match self {
            Self::Is => "is",
            Self::Contains => "contains",
            Self::Word => "word",
        }
    }
}

/// One condition: any of the values matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub field: Field,
    pub op: Op,
    pub values: Vec<String>,
}

/// What a rule does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Mute,
    Bookmark,
    Area(String),
    LowPriority,
    NoNotification,
    NeverMute,
}

impl Action {
    fn kind(&self) -> &'static str {
        match self {
            Self::Mute => "mute",
            Self::Bookmark => "bookmark",
            Self::Area(_) => "area",
            Self::LowPriority => "low_priority",
            Self::NoNotification => "no_notification",
            Self::NeverMute => "never_mute",
        }
    }
}

/// How the conditions of a rule are combined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combine {
    All,
    Any,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub combine: Combine,
    pub conditions: Vec<Condition>,
    pub actions: Vec<Action>,
    /// When this rule matches, later rules are not looked at.
    pub stop: bool,
}

/// A message as a rule sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Candidate {
    /// The account key (`corp:p1`).
    pub account: String,
    pub sender: String,
    pub sender_id: String,
    pub conversation: String,
    pub title: String,
    pub text: String,
}

/// What the rules decided for one message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    pub mute: bool,
    pub no_notification: bool,
    pub never_mute: bool,
    pub low_priority: bool,
    pub bookmark: bool,
    pub area: Option<String>,
    /// The ids of the rules that matched, in order.
    pub matched: Vec<String>,
}

impl Verdict {
    /// The notification of the message is held back. `never_mute` wins over both holders.
    pub fn silenced(&self) -> bool {
        (self.mute || self.no_notification) && !self.never_mute
    }

    /// The conversation is muted here.
    pub fn mutes_conversation(&self) -> bool {
        self.mute && !self.never_mute
    }

    pub fn is_empty(&self) -> bool {
        self.matched.is_empty()
    }
}

fn lower(s: &str) -> String {
    s.to_lowercase()
}

/// Whether `needle` stands in `hay` as a word: not touching a letter or a digit on either
/// side. Both are lower case already.
fn has_word(hay: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(at) = hay[from..].find(needle) {
        let start = from + at;
        let end = start + needle.len();
        let before = hay[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after = hay[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if before && after {
            return true;
        }
        // The next place to look: one character on.
        from = start + hay[start..].chars().next().map_or(1, char::len_utf8);
        if from >= hay.len() {
            return false;
        }
    }
    false
}

impl Condition {
    pub fn matches(&self, c: &Candidate) -> bool {
        match self.field {
            Field::Account => self.values.contains(&c.account),
            Field::Sender => {
                let name = lower(&c.sender);
                self.values.iter().any(|v| {
                    let v = lower(v);
                    // An id is compared as it is, never by a part.
                    (!c.sender_id.is_empty() && v == lower(&c.sender_id))
                        || match self.op {
                            Op::Contains => !v.is_empty() && name.contains(&v),
                            _ => name == v,
                        }
                })
            }
            Field::Conversation => {
                let title = lower(&c.title);
                self.values.iter().any(|v| {
                    let v = lower(v);
                    v == lower(&c.conversation)
                        || match self.op {
                            Op::Contains => !v.is_empty() && title.contains(&v),
                            _ => title == v,
                        }
                })
            }
            Field::Keyword => {
                let text: String = c.text.chars().take(MAX_TEXT_CHARS).collect();
                let text = lower(&text);
                self.values.iter().any(|v| {
                    let v = lower(v);
                    match self.op {
                        Op::Word => has_word(&text, &v),
                        _ => text.contains(&v),
                    }
                })
            }
        }
    }
}

impl Rule {
    /// Whether the conditions hold for the message (a disabled rule is not asked).
    pub fn matches(&self, c: &Candidate) -> bool {
        match self.combine {
            Combine::All => self.conditions.iter().all(|k| k.matches(c)),
            Combine::Any => self.conditions.iter().any(|k| k.matches(c)),
        }
    }
}

/// An ordered list of rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    pub list: Vec<Rule>,
}

impl Rules {
    /// Runs the rules, in order, on one message.
    pub fn evaluate(&self, c: &Candidate) -> Verdict {
        let mut v = Verdict::default();
        for r in self.list.iter().filter(|r| r.enabled) {
            if !r.matches(c) {
                continue;
            }
            v.matched.push(r.id.clone());
            for a in &r.actions {
                match a {
                    Action::Mute => v.mute = true,
                    Action::Bookmark => v.bookmark = true,
                    Action::Area(id) => {
                        v.area.get_or_insert_with(|| id.clone());
                    }
                    Action::LowPriority => v.low_priority = true,
                    Action::NoNotification => v.no_notification = true,
                    Action::NeverMute => v.never_mute = true,
                }
            }
            if r.stop {
                break;
            }
        }
        v
    }

    /// The ids of the rules that match each message of `sample`.
    #[cfg(test)]
    pub fn preview(&self, sample: &[Candidate]) -> Vec<Vec<String>> {
        sample.iter().map(|c| self.evaluate(c).matched).collect()
    }
}

// ---- the text form ----

/// Why a rules text was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// Larger than [`MAX_JSON_BYTES`].
    TooBig,
    /// Not JSON, or not an object with the pieces it needs.
    NotRules,
    /// A version this program does not know.
    TooNew,
    /// More than [`MAX_RULES`] rules.
    TooMany,
    /// The rule at this position (from 1) breaks the schema.
    Rule(usize),
}

/// What [`parse`] read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub rules: Rules,
    /// Keys that were not understood, by place (`rules[2].colour`). At most 20.
    pub warnings: Vec<String>,
}

fn warn(w: &mut Vec<String>, place: &str, key: &str) {
    if w.len() < MAX_WARNINGS {
        let key: String = key.chars().take(30).filter(|c| !c.is_control()).collect();
        w.push(format!("{place}.{key}"));
    }
}

fn clean_text(s: &str, max: usize) -> Option<String> {
    let t = s.trim();
    (t.chars().count() <= max && !t.chars().any(char::is_control)).then(|| t.to_string())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_ID_CHARS
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A short random id for a rule.
pub fn new_rule_id() -> Option<String> {
    use std::fmt::Write as _;
    let mut b = [0u8; 6];
    getrandom::fill(&mut b).ok()?;
    let mut s = String::from("r-");
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    Some(s)
}

fn parse_condition(v: &Value, place: &str, w: &mut Vec<String>) -> Option<Condition> {
    let o = v.as_object()?;
    for k in o
        .keys()
        .filter(|k| !["field", "op", "values"].contains(&k.as_str()))
    {
        warn(w, place, k);
    }
    let field = Field::parse(o.get("field")?.as_str()?)?;
    let op = match (field, o.get("op")) {
        (Field::Account, None) => Op::Is,
        (Field::Account, Some(op)) => (op.as_str()? == "is").then_some(Op::Is)?,
        (Field::Keyword, None) => Op::Word,
        (Field::Keyword, Some(op)) => match op.as_str()? {
            "word" => Op::Word,
            "contains" => Op::Contains,
            _ => return None,
        },
        (_, None) => Op::Contains,
        (_, Some(op)) => match op.as_str()? {
            "is" => Op::Is,
            "contains" => Op::Contains,
            _ => return None,
        },
    };
    let list = o.get("values")?.as_array()?;
    if list.is_empty() || list.len() > MAX_VALUES {
        return None;
    }
    let mut values = Vec::new();
    for item in list {
        let t = clean_text(item.as_str()?, MAX_VALUE_CHARS).filter(|t| !t.is_empty())?;
        if !values.contains(&t) {
            values.push(t);
        }
    }
    Some(Condition { field, op, values })
}

fn parse_action(v: &Value, place: &str, w: &mut Vec<String>) -> Option<Action> {
    let o = v.as_object()?;
    for k in o.keys().filter(|k| !["type", "area"].contains(&k.as_str())) {
        warn(w, place, k);
    }
    Some(match o.get("type")?.as_str()? {
        "mute" => Action::Mute,
        "bookmark" => Action::Bookmark,
        "low_priority" => Action::LowPriority,
        "no_notification" => Action::NoNotification,
        "never_mute" => Action::NeverMute,
        "area" => {
            let id = o.get("area")?.as_str()?;
            // An area id as the program makes them (`area-` and hex), or any plain id.
            valid_id(id).then(|| Action::Area(id.to_string()))?
        }
        _ => return None,
    })
}

fn parse_rule(v: &Value, n: usize, w: &mut Vec<String>) -> Option<Rule> {
    let o = v.as_object()?;
    let place = format!("rules[{n}]");
    for k in o.keys().filter(|k| {
        ![
            "id",
            "name",
            "enabled",
            "match",
            "conditions",
            "actions",
            "stop",
        ]
        .contains(&k.as_str())
    }) {
        warn(w, &place, k);
    }
    let id = match o.get("id") {
        Some(Value::String(s)) if valid_id(s) => s.clone(),
        Some(_) => return None,
        None => String::new(),
    };
    let name = match o.get("name") {
        Some(Value::String(s)) => clean_text(s, MAX_NAME_CHARS)?,
        Some(_) => return None,
        None => String::new(),
    };
    let flag = |k: &str, d: bool| match o.get(k) {
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => None,
        None => Some(d),
    };
    let enabled = flag("enabled", true)?;
    let stop = flag("stop", false)?;
    let combine = match o.get("match") {
        None => Combine::All,
        Some(Value::String(s)) if s == "all" => Combine::All,
        Some(Value::String(s)) if s == "any" => Combine::Any,
        Some(_) => return None,
    };
    let conds = o.get("conditions")?.as_array()?;
    if conds.is_empty() || conds.len() > MAX_CONDITIONS {
        return None;
    }
    let conditions = conds
        .iter()
        .enumerate()
        .map(|(i, c)| parse_condition(c, &format!("{place}.conditions[{}]", i + 1), w))
        .collect::<Option<Vec<_>>>()?;
    let acts = o.get("actions")?.as_array()?;
    if acts.is_empty() || acts.len() > MAX_ACTIONS {
        return None;
    }
    let mut actions: Vec<Action> = Vec::new();
    for (i, a) in acts.iter().enumerate() {
        let a = parse_action(a, &format!("{place}.actions[{}]", i + 1), w)?;
        // The same action twice is one; two different areas keep the first.
        if !actions.iter().any(|x| x.kind() == a.kind()) {
            actions.push(a);
        }
    }
    Some(Rule {
        id,
        name,
        enabled,
        combine,
        conditions,
        actions,
        stop,
    })
}

/// Reads a rules text. Rules without an id get one; two rules with one id are refused.
///
/// # Errors
/// [`ParseError`]: too big, not rules, a newer version, too many rules, or the number of
/// the first rule that breaks the schema.
pub fn parse(text: &str) -> Result<Parsed, ParseError> {
    if text.len() > MAX_JSON_BYTES {
        return Err(ParseError::TooBig);
    }
    let v: Value = serde_json::from_str(text).map_err(|_| ParseError::NotRules)?;
    let o = v.as_object().ok_or(ParseError::NotRules)?;
    let version = o
        .get("version")
        .and_then(Value::as_u64)
        .ok_or(ParseError::NotRules)?;
    if version == 0 {
        return Err(ParseError::NotRules);
    }
    if version > VERSION {
        return Err(ParseError::TooNew);
    }
    let mut warnings = Vec::new();
    for k in o
        .keys()
        .filter(|k| !["version", "rules", "routes"].contains(&k.as_str()))
    {
        warn(&mut warnings, "root", k);
    }
    let list = o
        .get("rules")
        .and_then(Value::as_array)
        .ok_or(ParseError::NotRules)?;
    if list.len() > MAX_RULES {
        return Err(ParseError::TooMany);
    }
    let mut rules: Vec<Rule> = Vec::new();
    for (i, r) in list.iter().enumerate() {
        let mut rule = parse_rule(r, i + 1, &mut warnings).ok_or(ParseError::Rule(i + 1))?;
        if rule.id.is_empty() {
            rule.id = new_rule_id().ok_or(ParseError::Rule(i + 1))?;
        }
        if rules.iter().any(|x| x.id == rule.id) {
            return Err(ParseError::Rule(i + 1));
        }
        rules.push(rule);
    }
    Ok(Parsed {
        rules: Rules { list: rules },
        warnings,
    })
}

impl Rule {
    pub fn to_value(&self) -> Value {
        let conditions: Vec<Value> = self
            .conditions
            .iter()
            .map(|c| json!({"field": c.field.name(), "op": c.op.name(), "values": c.values}))
            .collect();
        let actions: Vec<Value> = self
            .actions
            .iter()
            .map(|a| match a {
                Action::Area(id) => json!({"type": "area", "area": id}),
                a => json!({"type": a.kind()}),
            })
            .collect();
        json!({
            "id": self.id,
            "name": self.name,
            "enabled": self.enabled,
            "match": match self.combine { Combine::All => "all", Combine::Any => "any" },
            "conditions": conditions,
            "actions": actions,
            "stop": self.stop,
        })
    }
}

impl Rules {
    /// The text form, as an export writes it.
    pub fn to_value(&self) -> Value {
        let mut o = Map::new();
        o.insert("version".into(), json!(VERSION));
        o.insert(
            "rules".into(),
            Value::Array(self.list.iter().map(Rule::to_value).collect()),
        );
        Value::Object(o)
    }
}

/// Makes a rule from the editor's JSON (one rule, same schema). Gives it an id when it has none.
///
/// # Errors
/// [`ParseError::Rule`] when it breaks the schema.
pub fn parse_one(text: &str) -> Result<Rule, ParseError> {
    if text.len() > MAX_JSON_BYTES {
        return Err(ParseError::TooBig);
    }
    let v: Value = serde_json::from_str(text).map_err(|_| ParseError::NotRules)?;
    let mut warnings = Vec::new();
    let mut rule = parse_rule(&v, 1, &mut warnings).ok_or(ParseError::Rule(1))?;
    if rule.id.is_empty() {
        rule.id = new_rule_id().ok_or(ParseError::Rule(1))?;
    }
    Ok(rule)
}

#[cfg(test)]
mod tests;
