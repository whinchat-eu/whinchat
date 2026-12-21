//! The registry of the command palette: what the person can do from Ctrl+K.
//!
//! A feature registers [`Entry`] values (an id, a translated title, keywords, a
//! predicate that says whether the command is available now, and a handler). The
//! palette asks [`CommandRegistry::list`] with what was typed and shows the hits ranked
//! by the fuzzy matcher; choosing one calls [`CommandRegistry::run`], which checks the
//! predicate again. A handler runs in the core and returns an [`Outcome`]: either an
//! action for the interface (open a page, a view or a dialog) or a core command.
//!
//! Entries that depend on data (one per area, one per account) come from providers: a
//! function that gives the entries for the moment the palette asks.

use std::sync::Arc;

use super::fuzzy;
use crate::core::Command;

/// The most entries (static and from providers) the registry holds or lists.
pub const MAX_ENTRIES: usize = 512;

/// What the predicates and handlers may look at; built by the hub when the palette asks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandCtx {
    pub has_accounts: bool,
    pub has_conversation: bool,
    /// At least one account offers a calendar.
    pub has_calendar: bool,
    /// The notifications are paused.
    pub paused: bool,
    /// `(id, name)` of the areas.
    pub areas: Vec<(String, String)>,
    /// `(id, label)` of the accounts.
    pub accounts: Vec<(String, String)>,
}

/// What a command does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The interface does it: `action` is one of the names in `docs/quick-access.md`
    /// (`settings`, `area`, `account`, `later`, `bookmarks`, ...), `arg` its argument.
    Ui { action: String, arg: String },
    /// The core does it.
    Core(Command),
}

impl Outcome {
    pub fn ui(action: &str, arg: &str) -> Self {
        Self::Ui {
            action: action.to_string(),
            arg: arg.to_string(),
        }
    }
}

/// The title of an entry: a key of the GUI texts, or text that is already translated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Title {
    Key(String),
    /// A key with the one argument `name` (`{ $name }` in the text).
    KeyName(String, String),
    #[allow(dead_code)] // for `Entry::fixed`, used by features with a title of their own
    Text(String),
}

pub type Predicate = Arc<dyn Fn(&CommandCtx) -> bool + Send + Sync>;
pub type Handler = Arc<dyn Fn(&CommandCtx) -> Outcome + Send + Sync>;
pub type Provider = Arc<dyn Fn(&CommandCtx) -> Vec<Entry> + Send + Sync>;

/// One command.
#[derive(Clone)]
pub struct Entry {
    /// Stable and unique, e.g. `settings.privacy`.
    pub id: String,
    pub title: Title,
    /// The key of a GUI text with more words to find the command by (space separated);
    /// `None` for none.
    pub keywords: Option<String>,
    /// `None`: always available.
    pub enabled: Option<Predicate>,
    pub handler: Handler,
}

impl Entry {
    pub fn new(id: &str, title_key: &str, handler: Handler) -> Self {
        Self {
            id: id.to_string(),
            title: Title::Key(title_key.to_string()),
            keywords: Some(format!("{title_key}-keywords")),
            enabled: None,
            handler,
        }
    }

    #[must_use]
    pub fn when(mut self, p: impl Fn(&CommandCtx) -> bool + Send + Sync + 'static) -> Self {
        self.enabled = Some(Arc::new(p));
        self
    }

    /// An entry whose title is the text `key` with `name` in it; `words` are more words to find
    /// it by.
    pub fn named(id: &str, key: &str, name: &str, words: &str, outcome: Outcome) -> Self {
        Self {
            id: id.to_string(),
            title: Title::KeyName(key.to_string(), name.to_string()),
            keywords: None,
            enabled: None,
            handler: Arc::new(move |_| outcome.clone()),
        }
        .with_words(&format!("{name} {words}"))
    }

    /// An entry with a fixed outcome and a title that is already translated.
    #[allow(dead_code)] // the API for features that add commands
    pub fn fixed(id: &str, title: &str, keywords: &str, outcome: Outcome) -> Self {
        Self {
            id: id.to_string(),
            title: Title::Text(title.to_string()),
            keywords: None,
            enabled: None,
            handler: Arc::new(move |_| outcome.clone()),
        }
        .with_words(keywords)
    }

    fn with_words(mut self, words: &str) -> Self {
        if !words.is_empty() {
            self.keywords = Some(format!("={words}"));
        }
        self
    }

    fn available(&self, ctx: &CommandCtx) -> bool {
        self.enabled.as_ref().is_none_or(|p| p(ctx))
    }
}

/// An entry as the palette shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub id: String,
    pub title: String,
    pub score: i64,
}

/// Looks a text up: the GUI texts of the current language (the key itself when missing); the
/// second argument is the arguments as a JSON object.
pub type Translate<'a> = &'a dyn Fn(&str, Option<&str>) -> String;

#[derive(Default)]
pub struct CommandRegistry {
    entries: Vec<Entry>,
    providers: Vec<Provider>,
}

impl CommandRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a command. `false` (nothing added) for an empty or taken id, or when full.
    pub fn register(&mut self, entry: Entry) -> bool {
        if entry.id.is_empty() || self.entries.len() >= MAX_ENTRIES || self.has(&entry.id) {
            return false;
        }
        self.entries.push(entry);
        true
    }

    pub fn register_provider(&mut self, p: Provider) {
        if self.providers.len() < 32 {
            self.providers.push(p);
        }
    }

    #[allow(dead_code)] // the API for features that add commands
    pub fn unregister(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn has(&self, id: &str) -> bool {
        self.entries.iter().any(|e| e.id == id)
    }

    /// Static entries first, then those of the providers, each bounded.
    fn all(&self, ctx: &CommandCtx) -> Vec<Entry> {
        let mut all = self.entries.clone();
        for p in &self.providers {
            for e in p(ctx) {
                if !e.id.is_empty() && all.len() < MAX_ENTRIES && !all.iter().any(|a| a.id == e.id)
                {
                    all.push(e);
                }
            }
        }
        all
    }

    fn title_of(e: &Entry, tr: Translate<'_>) -> String {
        match &e.title {
            Title::Key(k) => tr(k, None),
            Title::KeyName(k, name) => {
                tr(k, Some(&serde_json::json!({ "name": name }).to_string()))
            }
            Title::Text(t) => t.clone(),
        }
    }

    fn words_of(e: &Entry, tr: Translate<'_>) -> String {
        let Some(k) = &e.keywords else {
            return String::new();
        };
        if let Some(words) = k.strip_prefix('=') {
            return words.to_string();
        }
        let t = tr(k, None);
        // A missing text comes back as its key: no keywords then.
        if t == *k { String::new() } else { t }
    }

    /// The available commands that match `query`, best first (at most `limit`). An empty
    /// query lists them in the order they were registered.
    pub fn list(&self, query: &str, ctx: &CommandCtx, tr: Translate<'_>, limit: usize) -> Vec<Hit> {
        let mut hits: Vec<(usize, Hit)> = Vec::new();
        for (order, e) in self.all(ctx).iter().enumerate() {
            if !e.available(ctx) {
                continue;
            }
            let title = Self::title_of(e, tr);
            let words = Self::words_of(e, tr);
            // The title counts most, then the extra words (a little less).
            let by_title = fuzzy::score(query, &title).map(|s| s * 3);
            let by_words = fuzzy::score(query, &words).map(|s| s * 2);
            let Some(score) = by_title.max(by_words) else {
                continue;
            };
            hits.push((
                order,
                Hit {
                    id: e.id.clone(),
                    title,
                    score,
                },
            ));
        }
        hits.sort_by(|a, b| b.1.score.cmp(&a.1.score).then(a.0.cmp(&b.0)));
        hits.into_iter().map(|(_, h)| h).take(limit).collect()
    }

    /// Runs a command; `None` when there is none with this id or it is not available now.
    pub fn run(&self, id: &str, ctx: &CommandCtx) -> Option<Outcome> {
        let e = self.all(ctx).into_iter().find(|e| e.id == id)?;
        e.available(ctx).then(|| (e.handler)(ctx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(k: &str, args: Option<&str>) -> String {
        if let Some(a) = args {
            return format!("{k} {a}");
        }
        match k {
            "cmd-a" => "Open settings".into(),
            "cmd-b" => "Pause notifications".into(),
            "cmd-b-keywords" => "dnd quiet mute".into(),
            "cmd-c" => "Resume notifications".into(),
            other => other.to_string(),
        }
    }

    fn ui(a: &str) -> Handler {
        let a = a.to_string();
        Arc::new(move |_| Outcome::ui(&a, ""))
    }

    fn reg() -> CommandRegistry {
        let mut r = CommandRegistry::new();
        assert!(r.register(Entry::new("a", "cmd-a", ui("a"))));
        assert!(r.register(Entry::new("b", "cmd-b", ui("b")).when(|c| !c.paused)));
        assert!(r.register(Entry::new("c", "cmd-c", ui("c")).when(|c| c.paused)));
        r
    }

    #[test]
    fn ids_are_unique_and_not_empty() {
        let mut r = reg();
        assert!(!r.register(Entry::new("a", "cmd-a", ui("x"))));
        assert!(!r.register(Entry::new("", "cmd-a", ui("x"))));
        assert!(r.unregister("a"));
        assert!(!r.unregister("a"));
        assert!(r.register(Entry::new("a", "cmd-a", ui("x"))));
    }

    #[test]
    fn the_predicate_decides_what_is_listed_and_what_runs() {
        let r = reg();
        let mut ctx = CommandCtx::default();
        let ids = |ctx: &CommandCtx| {
            r.list("", ctx, &tr, 10)
                .into_iter()
                .map(|h| h.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&ctx), ["a", "b"]);
        assert!(r.run("c", &ctx).is_none());
        assert_eq!(r.run("b", &ctx), Some(Outcome::ui("b", "")));
        ctx.paused = true;
        assert_eq!(ids(&ctx), ["a", "c"]);
        assert!(r.run("b", &ctx).is_none());
        assert!(r.run("nope", &ctx).is_none());
    }

    #[test]
    fn keywords_find_a_command_and_the_title_ranks_higher() {
        let r = reg();
        let ctx = CommandCtx::default();
        let hits = r.list("quiet", &ctx, &tr, 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "b");
        assert_eq!(hits[0].title, "Pause notifications");
        let hits = r.list("not", &ctx, &tr, 10);
        assert_eq!(hits[0].id, "b");
        assert!(r.list("zzz", &ctx, &tr, 10).is_empty());
        let hits = r.list("set", &ctx, &tr, 10);
        assert_eq!(hits[0].id, "a");
    }

    #[test]
    fn the_limit_and_unicode_hold() {
        let mut r = CommandRegistry::new();
        for i in 0..20 {
            r.register(Entry::fixed(
                &format!("x{i}"),
                &format!("Äpfel {i}"),
                "",
                Outcome::ui("x", ""),
            ));
        }
        assert_eq!(r.list("", &CommandCtx::default(), &tr, 5).len(), 5);
        assert_eq!(r.list("apfel 1", &CommandCtx::default(), &tr, 50).len(), 11);
    }

    #[test]
    fn providers_add_entries_for_the_moment() {
        let mut r = reg();
        r.register_provider(Arc::new(|ctx| {
            ctx.areas
                .iter()
                .map(|(id, name)| {
                    Entry::fixed(
                        &format!("area.{id}"),
                        &format!("Area: {name}"),
                        "",
                        Outcome::ui("area", id),
                    )
                })
                .collect()
        }));
        let ctx = CommandCtx {
            areas: vec![("w".into(), "Work".into()), ("h".into(), "Home".into())],
            ..CommandCtx::default()
        };
        let hits = r.list("work", &ctx, &tr, 10);
        assert_eq!(hits[0].id, "area.w");
        assert_eq!(r.run("area.h", &ctx), Some(Outcome::ui("area", "h")));
        assert!(r.run("area.h", &CommandCtx::default()).is_none());
        // A provider cannot take over the id of a registered command.
        r.register_provider(Arc::new(|_| {
            vec![Entry::fixed("a", "Evil", "", Outcome::ui("evil", ""))]
        }));
        assert_eq!(r.run("a", &ctx), Some(Outcome::ui("a", "")));
    }

    #[test]
    fn the_registry_is_bounded() {
        let mut r = CommandRegistry::new();
        for i in 0..MAX_ENTRIES + 10 {
            r.register(Entry::fixed(
                &format!("e{i}"),
                "t",
                "",
                Outcome::ui("x", ""),
            ));
        }
        assert_eq!(
            r.list("", &CommandCtx::default(), &tr, 10_000).len(),
            MAX_ENTRIES
        );
        r.register_provider(Arc::new(|_| {
            (0..2000)
                .map(|i| Entry::fixed(&format!("p{i}"), "t", "", Outcome::ui("x", "")))
                .collect()
        }));
        assert_eq!(
            r.list("", &CommandCtx::default(), &tr, 10_000).len(),
            MAX_ENTRIES
        );
    }
}
