//! The hub's side of the rules (`core::rules`): the rules file, what the rules did to
//! conversations (routes), the preview, import and export, and the hook that applies them to
//! an incoming message before the notification is decided.
//!
//! Everything here is local. The rules file `rules.json` (mode 0600, not secret) is next to
//! `gui.json`; it holds the rules and the routes. It is read through the strict reader of
//! `core::rules`: a file that does not read is moved aside as `rules.json.rejected` and the
//! list starts empty, so one flaw never half applies a list and the person's text is not lost.
//! Nothing is logged: not a rule, not a name, not a message.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Value, json};

use super::{Arc, Inner, lock};
use crate::core::attach;
use crate::core::fsutil;
use crate::core::notify::Incoming;
use crate::core::rules::{
    self, Candidate, MAX_JSON_BYTES, ParseError, Rule, Rules, parse, parse_one,
};
use crate::core::state::{Route, conv_key};
use crate::core::{RulesCommand, RulesView};

/// The messages kept for the preview of a rule (memory only, never written).
const SAMPLE: usize = 200;
/// How much of a sample's text is kept.
const SAMPLE_TEXT: usize = 400;
/// The most routes kept (conversations that a rule changed).
const MAX_ROUTES: usize = 500;
/// The longest conversation key of a route that a stored file keeps.
const MAX_ROUTE_KEY: usize = 400;
/// How many matches the preview lists.
const PREVIEW_MAX: usize = 20;
/// The most of a rules file read (start or import): the file and an export are written
/// pretty-printed and the file holds the routes too, so the text is larger than its rules.
const FILE_BYTES: u64 = 4 * MAX_JSON_BYTES as u64;

#[derive(Default)]
struct Data {
    rules: Rules,
    routes: HashMap<String, Route>,
    recent: VecDeque<Candidate>,
    /// What the last action said, as JSON for the page.
    status_json: String,
    /// The preview of the rule in the editor.
    test_json: String,
    /// The rules file could not be read and was moved aside.
    rejected: bool,
}

pub(super) struct RulesHub {
    path: Option<PathBuf>,
    data: Mutex<Data>,
}

fn route_to_value(r: &Route) -> Value {
    json!({"area": r.area, "low": r.low, "muted": r.muted})
}

/// The rules of a rules file in the compact form that [`MAX_JSON_BYTES`] counts, without the
/// routes: [`RulesHub::store`] measures that form, so every list it kept reads back.
fn rules_only(v: &Value) -> String {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        o.remove("routes");
    }
    v.to_string()
}

/// The routes of a stored file; whatever does not fit is dropped.
fn routes_from_value(v: &Value) -> HashMap<String, Route> {
    let mut out = HashMap::new();
    let Some(o) = v.get("routes").and_then(Value::as_object) else {
        return out;
    };
    for (k, r) in o.iter().take(MAX_ROUTES) {
        if k.len() > MAX_ROUTE_KEY || r.as_object().is_none() {
            continue;
        }
        let route = Route {
            area: r
                .get("area")
                .and_then(Value::as_str)
                .filter(|a| !a.is_empty() && a.len() <= rules::MAX_ID_CHARS)
                .map(str::to_string),
            low: r.get("low").and_then(Value::as_bool) == Some(true),
            muted: r.get("muted").and_then(Value::as_bool) == Some(true),
        };
        if !route.is_empty() {
            out.insert(k.clone(), route);
        }
    }
    out
}

impl RulesHub {
    /// Reads the file (`None`: nothing is stored).
    pub(super) fn load(path: Option<PathBuf>) -> Self {
        let mut data = Data::default();
        if let Some(p) = path.as_deref()
            && p.exists()
        {
            // The file holds the rules and the routes; only the rules count against their limit.
            let text = fsutil::read_bounded(p, FILE_BYTES);
            let value = text
                .as_deref()
                .and_then(|t| serde_json::from_str::<Value>(t).ok());
            let rules_only = value.as_ref().map(rules_only);
            if let Some((Ok(parsed), Some(v))) = rules_only.as_deref().map(|t| (parse(t), &value)) {
                data.rules = parsed.rules;
                data.routes = routes_from_value(v);
            } else {
                // Moved aside, not deleted: the person's rules are not ours to destroy, and an
                // earlier copy is never replaced (`.rejected-2`, ...).
                crate::core::profilecheck::move_aside_as(p, "rejected");
                data.rejected = true;
            }
        }
        Self {
            path,
            data: Mutex::new(data),
        }
    }

    /// Writes the file; an empty state leaves no file.
    fn save(&self, d: &Data) {
        let Some(p) = &self.path else { return };
        if d.rules.list.is_empty() && d.routes.is_empty() {
            let _ = std::fs::remove_file(p);
            return;
        }
        let mut v = d.rules.to_value();
        let mut routes: Vec<_> = d.routes.iter().collect();
        routes.sort_by(|a, b| a.0.cmp(b.0));
        v["routes"] = Value::Object(
            routes
                .into_iter()
                .map(|(k, r)| (k.clone(), route_to_value(r)))
                .collect(),
        );
        let mut text = serde_json::to_string_pretty(&v).unwrap_or_default();
        text.push('\n');
        let _ = fsutil::write_private_atomic(p, text.as_bytes());
    }

    /// Takes `list` as the rules and writes the file. A list larger than [`load`](Self::load)
    /// reads is refused and the old one stays: the next start would set the file aside and
    /// every rule would be gone.
    fn store(&self, d: &mut Data, list: Vec<Rule>) -> Result<usize, ParseError> {
        let rules = Rules { list };
        if rules.to_value().to_string().len() > MAX_JSON_BYTES {
            return Err(ParseError::TooBig);
        }
        d.rules = rules;
        self.save(d);
        Ok(d.rules.list.len())
    }
}

/// The text key part of a refusal.
fn error_name(e: &ParseError) -> (&'static str, usize) {
    match e {
        ParseError::TooBig => ("too-big", 0),
        ParseError::NotRules => ("not-rules", 0),
        ParseError::TooNew => ("too-new", 0),
        ParseError::TooMany => ("too-many", 0),
        ParseError::Rule(n) => ("rule", *n),
    }
}

fn status(op: &str, result: Result<usize, ParseError>, warnings: &[String]) -> String {
    match result {
        Ok(count) => json!({"op": op, "ok": true, "count": count, "warnings": warnings}),
        Err(e) => {
            let (name, rule) = error_name(&e);
            json!({"op": op, "ok": false, "error": name, "rule": rule})
        }
    }
    .to_string()
}

fn candidate_of(i: &Incoming) -> Candidate {
    Candidate {
        account: i.account.clone(),
        sender: i.sender.clone(),
        sender_id: i.sender_id.clone(),
        conversation: i.conversation.clone(),
        title: i.title.clone(),
        text: i.text.clone(),
    }
}

impl Inner {
    /// Gives the state what the file said about conversations (at the start).
    pub(super) fn rules_init(&self) {
        let routes = lock(&self.rules.data).routes.clone();
        if !routes.is_empty() {
            self.update(|s| s.set_routes(routes));
        }
    }

    /// Runs the rules on an incoming message and returns what the notification decision
    /// should see: `muted` is set for a message a rule holds back, and cleared for one a
    /// rule lets through whatever else mutes it. Conversation routes (area, order, mute)
    /// are changed as the rules say. Own messages and edits are not looked at.
    pub(super) fn rules_apply(self: &Arc<Self>, incoming: &Incoming) -> Incoming {
        let mut out = incoming.clone();
        if incoming.from_me || incoming.revised {
            return out;
        }
        let key = conv_key(&incoming.account, &incoming.conversation);
        let cand = candidate_of(incoming);
        let (verdict, routes) = {
            let mut d = lock(&self.rules.data);
            let mut sample = cand.clone();
            sample.text = sample.text.chars().take(SAMPLE_TEXT).collect();
            d.recent.push_back(sample);
            while d.recent.len() > SAMPLE {
                d.recent.pop_front();
            }
            let verdict = d.rules.evaluate(&cand);
            let before = d.routes.get(&key).cloned().unwrap_or_default();
            let mut route = before.clone();
            route.muted |= verdict.mutes_conversation();
            route.low |= verdict.low_priority;
            if let Some(area) = &verdict.area
                && self.read(|s| s.has_area(area))
            {
                route.area = Some(String::clone(area));
            }
            let changed = route != before;
            if changed {
                if route.is_empty() {
                    d.routes.remove(&key);
                } else if (d.routes.len() < MAX_ROUTES || d.routes.contains_key(&key))
                    // As written (escaped), so the file stays within what the loader reads back.
                    && Value::from(key.as_str()).to_string().len() <= MAX_ROUTE_KEY
                {
                    d.routes.insert(key.clone(), route);
                }
                self.rules.save(&d);
            }
            (verdict, changed.then(|| d.routes.clone()))
        };
        if let Some(routes) = routes {
            self.update(|s| s.set_routes(routes));
        }
        // A conversation that a rule muted earlier stays muted for later messages.
        let held = lock(&self.rules.data)
            .routes
            .get(&key)
            .is_some_and(|r| r.muted);
        out.muted = if verdict.never_mute {
            false
        } else {
            incoming.muted || held || verdict.silenced()
        };
        if verdict.bookmark {
            self.rules_bookmark(incoming);
        }
        out
    }

    /// The action `bookmark`: the quick-access bookmarks take a reference to the message.
    fn rules_bookmark(self: &Arc<Self>, incoming: &Incoming) {
        self.quick_bookmark_by_rule(incoming);
    }

    /// An account is gone: its routes and samples go.
    pub(super) fn rules_forget_account(self: &Arc<Self>, account: &str) {
        let prefix = format!("{account}|");
        let routes = {
            let mut d = lock(&self.rules.data);
            d.recent.retain(|c| c.account != account);
            let before = d.routes.len();
            d.routes.retain(|k, _| !k.starts_with(&prefix));
            if d.routes.len() == before {
                return;
            }
            self.rules.save(&d);
            d.routes.clone()
        };
        self.update(|s| s.set_routes(routes));
    }

    /// "Delete all local data": the rules, the routes and the samples are forgotten (the
    /// file is removed with the other files).
    pub(super) fn rules_reset(self: &Arc<Self>) {
        *lock(&self.rules.data) = Data::default();
        self.update(|s| s.set_routes(HashMap::new()));
    }

    /// The samples go (the panic lock empties what is in memory).
    pub(super) fn rules_forget_samples(&self) {
        lock(&self.rules.data).recent.clear();
    }

    fn rules_say(&self, f: impl FnOnce(&mut Data)) {
        f(&mut lock(&self.rules.data));
        (self.on_change)();
    }

    pub(super) fn rules_command(self: &Arc<Self>, c: RulesCommand) {
        match c {
            RulesCommand::Save { rule_json } => match parse_one(&rule_json) {
                Ok(rule) => self.rules_save(rule),
                Err(e) => self.rules_say(|d| d.status_json = status("save", Err(e), &[])),
            },
            RulesCommand::Delete { id } => self.rules_edit("delete", |l| {
                let n = l.len();
                l.retain(|r| r.id != id);
                (l.len() != n).then_some(())
            }),
            RulesCommand::Move { id, up } => self.rules_edit("move", |l| {
                let at = l.iter().position(|r| r.id == id)?;
                let to = if up { at.checked_sub(1)? } else { at + 1 };
                (to < l.len()).then(|| l.swap(at, to))
            }),
            RulesCommand::SetEnabled { id, on } => self.rules_edit("enable", |l| {
                let r = l.iter_mut().find(|r| r.id == id)?;
                (r.enabled != on).then(|| r.enabled = on)
            }),
            RulesCommand::Test { rule_json } => self.rules_test(&rule_json),
            RulesCommand::Export { path } => self.rules_export(&path),
            RulesCommand::Import { path, replace } => self.rules_import(&path, replace),
            RulesCommand::ClearRoutes => {
                let empty = {
                    let mut d = lock(&self.rules.data);
                    d.routes.clear();
                    self.rules.save(&d);
                    d.status_json = status("routes", Ok(0), &[]);
                    HashMap::new()
                };
                self.update(|s| s.set_routes(empty));
            }
            RulesCommand::ClearStatus => self.rules_say(|d| {
                d.status_json.clear();
                d.test_json.clear();
            }),
        }
    }

    /// Adds a rule, or replaces the one with the same id.
    fn rules_save(self: &Arc<Self>, rule: Rule) {
        {
            let mut d = lock(&self.rules.data);
            let mut list = d.rules.list.clone();
            let r = match list.iter().position(|x| x.id == rule.id) {
                Some(at) => {
                    list[at] = rule;
                    Ok(())
                }
                None if list.len() >= rules::MAX_RULES => Err(ParseError::TooMany),
                None => {
                    list.push(rule);
                    Ok(())
                }
            }
            .and_then(|()| self.rules.store(&mut d, list));
            if r.is_ok() {
                d.rejected = false;
            }
            d.status_json = status("save", r, &[]);
        }
        (self.on_change)();
    }

    /// Changes the list; `f` says `None` when nothing changed.
    fn rules_edit(&self, op: &str, f: impl FnOnce(&mut Vec<Rule>) -> Option<()>) {
        let mut d = lock(&self.rules.data);
        let mut list = d.rules.list.clone();
        // (Switching a rule off makes its text one byte longer.)
        let r = match f(&mut list) {
            Some(()) => self.rules.store(&mut d, list),
            None => Ok(list.len()),
        };
        d.status_json = status(op, r, &[]);
        drop(d);
        (self.on_change)();
    }

    /// Which of the recent messages the rule would catch.
    fn rules_test(&self, rule_json: &str) {
        let out = match parse_one(rule_json) {
            Ok(mut rule) => {
                rule.enabled = true;
                let one = Rules { list: vec![rule] };
                let d = lock(&self.rules.data);
                let hits: Vec<Value> = d
                    .recent
                    .iter()
                    .rev()
                    .filter(|c| !one.evaluate(c).is_empty())
                    .take(PREVIEW_MAX)
                    .map(|c| {
                        json!({
                            "account": c.account,
                            "sender": c.sender,
                            "title": c.title,
                            "text": c.text.chars().take(80).collect::<String>(),
                        })
                    })
                    .collect();
                json!({"ok": true, "checked": d.recent.len(), "matches": hits})
            }
            Err(e) => {
                let (name, rule) = error_name(&e);
                json!({"ok": false, "error": name, "rule": rule})
            }
        };
        self.rules_say(|d| d.test_json = out.to_string());
    }

    /// Writes the rules to a file the person chose (only when asked).
    fn rules_export(&self, path: &str) {
        let Some(target) = attach::path_of(path) else {
            return self.rules_say(|d| {
                d.status_json =
                    json!({"op":"export","ok":false,"error":"write","rule":0}).to_string();
            });
        };
        let mut text = {
            let d = lock(&self.rules.data);
            serde_json::to_string_pretty(&d.rules.to_value()).unwrap_or_default()
        };
        text.push('\n');
        let ok = target.parent().is_some_and(Path::is_dir)
            && fsutil::write_private_atomic(&target, text.as_bytes()).is_ok();
        let count = lock(&self.rules.data).rules.list.len();
        self.rules_say(|d| {
            d.status_json = if ok {
                status("export", Ok(count), &[])
            } else {
                json!({"op":"export","ok":false,"error":"write","rule":0}).to_string()
            };
        });
    }

    /// Reads a rules file the person chose and replaces the list or adds to it.
    fn rules_import(&self, path: &str, replace: bool) {
        let read = attach::path_of(path).and_then(|p| fsutil::read_bounded(&p, FILE_BYTES));
        let Some(text) = read else {
            return self.rules_say(|d| {
                d.status_json =
                    json!({"op":"import","ok":false,"error":"read","rule":0}).to_string();
            });
        };
        // An export is pretty-printed and larger than its rules: the limit counts the compact
        // form, as at the start, so an export of a list that was kept imports again.
        let outcome = serde_json::from_str::<Value>(&text)
            .map_or(Err(ParseError::NotRules), |v| parse(&rules_only(&v)));
        let mut d = lock(&self.rules.data);
        d.status_json = match outcome {
            Ok(p) => {
                let mut list = if replace {
                    Vec::new()
                } else {
                    d.rules.list.clone()
                };
                for mut r in p.rules.list {
                    // An imported rule never takes the id of one that is there.
                    if list.iter().any(|x| x.id == r.id) {
                        r.id = rules::new_rule_id().unwrap_or(r.id);
                    }
                    list.push(r);
                }
                let r = if list.len() > rules::MAX_RULES {
                    Err(ParseError::TooMany)
                } else {
                    self.rules.store(&mut d, list)
                };
                status("import", r, &p.warnings)
            }
            Err(e) => status("import", Err(e), &[]),
        };
        drop(d);
        (self.on_change)();
    }

    pub(super) fn rules_view(&self) -> RulesView {
        let d = lock(&self.rules.data);
        let rules: Vec<Value> = d.rules.list.iter().map(Rule::to_value).collect();
        RulesView {
            rules_json: Value::Array(rules).to_string(),
            status_json: d.status_json.clone(),
            test_json: d.test_json.clone(),
            route_count: u32::try_from(d.routes.len()).unwrap_or(u32::MAX),
            rejected: d.rejected,
        }
    }
}

impl super::Core {
    /// What the `Rules` singleton shows.
    pub fn rules_view(&self) -> RulesView {
        self.inner.rules_view()
    }
}
