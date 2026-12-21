//! The QObject `Contacts`, a QML singleton beside `App`: the unified contact list over all
//! accounts, the suggestions, and the person's actions on the book (merge, unmerge, rename,
//! notes, colour, "not the same person"). Like `App` it owns no state; it mirrors
//! `Core::contacts_view`, and only while the contacts page is open (`activate`), so the list is
//! not worked out for every change of the core.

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
        #[qproperty(bool, active)]
        #[qproperty(QString, json)]
        #[qproperty(QString, status)]
        type Contacts = super::ContactsRust;

        #[qinvokable]
        fn init(self: Pin<&mut Contacts>);
        /// The contacts page is open (or closed): only then the list follows the core.
        #[qinvokable]
        fn activate(self: Pin<&mut Contacts>, on: bool);
        #[qinvokable]
        fn merge(self: &Contacts, a: &QString, b: &QString);
        #[qinvokable]
        fn unmerge(self: &Contacts, id: &QString, part: i32);
        #[qinvokable]
        #[cxx_name = "splitAll"]
        fn split_all(self: &Contacts, id: &QString);
        #[qinvokable]
        fn keep(self: &Contacts, id: &QString);
        #[qinvokable]
        fn rename(self: &Contacts, id: &QString, name: &QString);
        #[qinvokable]
        #[cxx_name = "setNotes"]
        fn set_notes_to(self: &Contacts, id: &QString, notes: &QString);
        #[qinvokable]
        #[cxx_name = "setAvatar"]
        fn set_avatar_to(self: &Contacts, id: &QString, avatar: &QString);
        /// "Not the same person": the pair is not suggested again.
        #[qinvokable]
        fn dismiss(self: &Contacts, a: &QString, b: &QString);
        #[qinvokable]
        #[cxx_name = "clearDismissed"]
        fn clear_dismissed(self: &Contacts);
        /// The entries that match a text (at most a few), as a JSON array.
        #[qinvokable]
        fn find(self: &Contacts, query: &QString) -> QString;
        /// The contact of a writer of an account, as JSON; empty for none.
        #[qinvokable]
        fn card(
            self: &Contacts,
            account_id: &QString,
            name: &QString,
            sender_id: &QString,
        ) -> QString;
    }

    impl cxx_qt::Threading for Contacts {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{Command, ContactsCommand, ContactsView};

#[derive(Default)]
pub struct ContactsRust {
    active: bool,
    json: QString,
    status: QString,
}

fn send(c: ContactsCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Contacts(c));
    }
}

fn q(v: &str) -> QString {
    QString::from(v)
}

impl qobject::Contacts {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh_view);
    }

    fn refresh_view(mut self: Pin<&mut Self>) {
        if !*self.active() {
            return;
        }
        let Some(core) = super::core() else { return };
        let v: ContactsView = core.contacts_view();
        self.as_mut().set_json(q(&v.json));
        self.as_mut().set_status(q(&v.status));
    }

    pub fn activate(mut self: Pin<&mut Self>, on: bool) {
        self.as_mut().set_active(on);
        if on {
            self.refresh_view();
        }
    }

    pub fn merge(&self, a: &QString, b: &QString) {
        send(ContactsCommand::Merge {
            a: a.to_string(),
            b: b.to_string(),
        });
    }

    pub fn unmerge(&self, id: &QString, part: i32) {
        if let Ok(part) = usize::try_from(part) {
            send(ContactsCommand::Unmerge {
                id: id.to_string(),
                part,
            });
        }
    }

    pub fn split_all(&self, id: &QString) {
        send(ContactsCommand::SplitAll(id.to_string()));
    }

    pub fn keep(&self, id: &QString) {
        send(ContactsCommand::Keep(id.to_string()));
    }

    pub fn rename(&self, id: &QString, name: &QString) {
        send(ContactsCommand::Rename {
            id: id.to_string(),
            name: name.to_string(),
        });
    }

    pub fn set_notes_to(&self, id: &QString, notes: &QString) {
        send(ContactsCommand::SetNotes {
            id: id.to_string(),
            notes: notes.to_string(),
        });
    }

    pub fn set_avatar_to(&self, id: &QString, avatar: &QString) {
        send(ContactsCommand::SetAvatar {
            id: id.to_string(),
            avatar: avatar.to_string(),
        });
    }

    pub fn dismiss(&self, a: &QString, b: &QString) {
        send(ContactsCommand::Dismiss {
            a: a.to_string(),
            b: b.to_string(),
        });
    }

    pub fn clear_dismissed(&self) {
        send(ContactsCommand::ClearDismissed);
    }

    pub fn find(&self, query: &QString) -> QString {
        super::core().map_or_else(|| q("[]"), |c| q(&c.contacts_find(&query.to_string())))
    }

    pub fn card(&self, account_id: &QString, name: &QString, sender_id: &QString) -> QString {
        super::core().map_or_else(QString::default, |c| {
            q(&c.contacts_card(
                &account_id.to_string(),
                &name.to_string(),
                &sender_id.to_string(),
            ))
        })
    }
}
