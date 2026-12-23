//! The QObject `Quick`, a QML singleton beside `App`: reply later, bookmarks, text
//! snippets and the command palette. Like `App` it owns no state; it mirrors
//! `Core::quick_view`, answers the lookups the views need and sends the person's actions as
//! commands. Everything it shows is local (see `docs/quick-access.md`).

// The invokables take `&self`; times arrive as doubles (QML numbers).
#![allow(clippy::float_cmp, clippy::too_many_arguments)]

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(QString, status)]
        #[qproperty(i32, revision)]
        #[qproperty(QString, later_json, cxx_name = "laterJson")]
        #[qproperty(QString, marks_json, cxx_name = "marksJson")]
        #[qproperty(i32, due_count, cxx_name = "dueCount")]
        #[qproperty(QString, snippets_json, cxx_name = "snippetsJson")]
        #[qproperty(QString, tags_json, cxx_name = "tagsJson")]
        #[qproperty(i32, bookmark_count, cxx_name = "bookmarkCount")]
        #[qproperty(QString, ui_action_json, cxx_name = "uiActionJson")]
        #[qproperty(QString, result_json, cxx_name = "resultJson")]
        type Quick = super::QuickRust;

        #[qinvokable]
        fn init(self: Pin<&mut Quick>);

        /// Marks a conversation "reply later"; `when` is `10m`, `1h`, `3h`, `evening`,
        /// `tomorrow`, `custom` (with `at_ms`) or `none`. `message_id` may be empty.
        #[qinvokable]
        #[cxx_name = "laterSet"]
        fn later_set(
            self: &Quick,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
            when: &QString,
            at_ms: f64,
        );
        #[qinvokable]
        #[cxx_name = "laterSnooze"]
        fn later_snooze(
            self: &Quick,
            account_id: &QString,
            conv_id: &QString,
            when: &QString,
            at_ms: f64,
        );
        #[qinvokable]
        #[cxx_name = "laterDone"]
        fn later_done(self: &Quick, account_id: &QString, conv_id: &QString);
        /// The mark of a conversation as JSON, `""` for none.
        #[qinvokable]
        #[cxx_name = "laterOf"]
        fn later_of(self: &Quick, account_id: &QString, conv_id: &QString) -> QString;

        #[qinvokable]
        #[cxx_name = "bookmarkSave"]
        fn bookmark_save(
            self: &Quick,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
            note: &QString,
            tag: &QString,
            keep_copy: bool,
            text: &QString,
            sender: &QString,
            sent_ms: f64,
        );
        #[qinvokable]
        #[cxx_name = "bookmarkUpdate"]
        fn bookmark_update(self: &Quick, id: &QString, note: &QString, tag: &QString);
        #[qinvokable]
        #[cxx_name = "bookmarkDropCopy"]
        fn bookmark_drop_copy(self: &Quick, id: &QString);
        #[qinvokable]
        #[cxx_name = "bookmarkRemove"]
        fn bookmark_remove(self: &Quick, id: &QString);
        /// The bookmarks that match as a JSON array, newest first. `tag` and `account_id`
        /// are exact when not empty.
        #[qinvokable]
        fn bookmarks(self: &Quick, query: &QString, tag: &QString, account_id: &QString)
        -> QString;
        /// The bookmark of a message (`message_id` empty: of the conversation), `""` for none.
        #[qinvokable]
        #[cxx_name = "bookmarkOf"]
        fn bookmark_of(
            self: &Quick,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
        ) -> QString;

        /// Saves a snippet; an empty `id` adds one, an empty `abbr` is none.
        #[qinvokable]
        #[cxx_name = "snippetSave"]
        fn snippet_save(self: &Quick, id: &QString, name: &QString, abbr: &QString, text: &QString);
        #[qinvokable]
        #[cxx_name = "snippetRemove"]
        fn snippet_remove(self: &Quick, id: &QString);
        /// Reads or writes the file the person chose in a file dialog (a path or a URL).
        #[qinvokable]
        #[cxx_name = "snippetImport"]
        fn snippet_import(self: &Quick, path: &QString);
        #[qinvokable]
        #[cxx_name = "snippetExport"]
        fn snippet_export(self: &Quick, path: &QString);
        /// The snippet with its placeholders filled in for this conversation.
        #[qinvokable]
        fn expand(self: &Quick, id: &QString, account_id: &QString, conv_id: &QString) -> QString;

        /// The commands that match as `[{id, title}]`, best first.
        #[qinvokable]
        fn commands(self: &Quick, query: &QString, limit: i32) -> QString;
        #[qinvokable]
        #[cxx_name = "runCommand"]
        fn run_command(self: &Quick, id: &QString);
        #[qinvokable]
        #[cxx_name = "dismissResult"]
        fn dismiss_result(self: &Quick);
    }

    impl cxx_qt::Threading for Quick {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{Command, QuickCommand, QuickView};

#[derive(Default)]
pub struct QuickRust {
    status: QString,
    revision: i32,
    later_json: QString,
    marks_json: QString,
    due_count: i32,
    snippets_json: QString,
    tags_json: QString,
    bookmark_count: i32,
    ui_action_json: QString,
    result_json: QString,
}

fn send(c: QuickCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Quick(c));
    }
}

fn q(v: &str) -> QString {
    QString::from(v)
}

fn s(v: &QString) -> String {
    v.to_string()
}

/// A time from QML as whole milliseconds; anything that is not a finite number is 0.
#[allow(clippy::cast_possible_truncation)]
fn millis(v: f64) -> i64 {
    if v.is_finite() { v as i64 } else { 0 }
}

impl qobject::Quick {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh);
        self.refresh();
    }

    fn refresh(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v: QuickView = core.quick_view();
        self.as_mut().set_status(q(&v.status));
        self.as_mut().set_revision(v.revision);
        self.as_mut().set_later_json(q(&v.later_json));
        self.as_mut().set_marks_json(q(&v.marks_json));
        self.as_mut().set_due_count(v.due_count);
        self.as_mut().set_snippets_json(q(&v.snippets_json));
        self.as_mut().set_tags_json(q(&v.tags_json));
        self.as_mut().set_bookmark_count(v.bookmark_count);
        self.as_mut().set_ui_action_json(q(&v.ui_action_json));
        self.as_mut().set_result_json(q(&v.result_json));
    }

    pub fn later_set(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
        when: &QString,
        at_ms: f64,
    ) {
        send(QuickCommand::LaterSet {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
            when: s(when),
            at_ms: millis(at_ms),
        });
    }

    pub fn later_snooze(
        &self,
        account_id: &QString,
        conv_id: &QString,
        when: &QString,
        at_ms: f64,
    ) {
        send(QuickCommand::LaterSnooze {
            account: s(account_id),
            conversation: s(conv_id),
            when: s(when),
            at_ms: millis(at_ms),
        });
    }

    pub fn later_done(&self, account_id: &QString, conv_id: &QString) {
        send(QuickCommand::LaterDone {
            account: s(account_id),
            conversation: s(conv_id),
        });
    }

    pub fn later_of(&self, account_id: &QString, conv_id: &QString) -> QString {
        super::core().map_or_else(QString::default, |c| {
            q(&c.quick_later_of(&s(account_id), &s(conv_id)))
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bookmark_save(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
        note: &QString,
        tag: &QString,
        keep_copy: bool,
        text: &QString,
        sender: &QString,
        sent_ms: f64,
    ) {
        send(QuickCommand::BookmarkSave {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
            note: s(note),
            tag: s(tag),
            keep_copy,
            text: s(text),
            sender: s(sender),
            sent_ms: millis(sent_ms),
        });
    }

    pub fn bookmark_update(&self, id: &QString, note: &QString, tag: &QString) {
        send(QuickCommand::BookmarkUpdate {
            id: s(id),
            note: s(note),
            tag: s(tag),
        });
    }

    pub fn bookmark_drop_copy(&self, id: &QString) {
        send(QuickCommand::BookmarkDropCopy(s(id)));
    }

    pub fn bookmark_remove(&self, id: &QString) {
        send(QuickCommand::BookmarkRemove(s(id)));
    }

    pub fn bookmarks(&self, query: &QString, tag: &QString, account_id: &QString) -> QString {
        super::core().map_or_else(QString::default, |c| {
            q(&c.quick_bookmarks(&s(query), &s(tag), &s(account_id)))
        })
    }

    pub fn bookmark_of(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
    ) -> QString {
        super::core().map_or_else(QString::default, |c| {
            q(&c.quick_bookmark_of(&s(account_id), &s(conv_id), &s(message_id)))
        })
    }

    pub fn snippet_save(&self, id: &QString, name: &QString, abbr: &QString, text: &QString) {
        send(QuickCommand::SnippetSave {
            id: s(id),
            name: s(name),
            abbr: s(abbr),
            text: s(text),
        });
    }

    pub fn snippet_remove(&self, id: &QString) {
        send(QuickCommand::SnippetRemove(s(id)));
    }

    pub fn snippet_import(&self, path: &QString) {
        send(QuickCommand::SnippetImport(s(path)));
    }

    pub fn snippet_export(&self, path: &QString) {
        send(QuickCommand::SnippetExport(s(path)));
    }

    pub fn expand(&self, id: &QString, account_id: &QString, conv_id: &QString) -> QString {
        super::core().map_or_else(QString::default, |c| {
            q(&c.quick_expand(&s(id), &s(account_id), &s(conv_id)))
        })
    }

    pub fn commands(&self, query: &QString, limit: i32) -> QString {
        super::core().map_or_else(QString::default, |c| {
            q(&c.quick_commands(&s(query), usize::try_from(limit).unwrap_or(0)))
        })
    }

    pub fn run_command(&self, id: &QString) {
        send(QuickCommand::RunCommand(s(id)));
    }

    pub fn dismiss_result(&self) {
        send(QuickCommand::DismissResult);
    }
}
