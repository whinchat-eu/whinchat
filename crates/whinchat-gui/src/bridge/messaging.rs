//! The QObject `Messaging`, a QML singleton beside `App`: what the backends offer for
//! messages, the files in flight, previews, the people found for a mention and the
//! drafts. Like `App` it owns no state; it mirrors `Core::messaging_view` and sends
//! the person's actions as commands.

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
        #[qproperty(QString, caps_json, cxx_name = "capsJson")]
        #[qproperty(QString, transfers_json, cxx_name = "transfersJson")]
        #[qproperty(i32, thumbs_revision, cxx_name = "thumbsRevision")]
        #[qproperty(QString, people_json, cxx_name = "peopleJson")]
        #[qproperty(QString, people_query, cxx_name = "peopleQuery")]
        #[qproperty(QString, drafts_status, cxx_name = "draftsStatus")]
        #[qproperty(QString, draft_keys_json, cxx_name = "draftKeysJson")]
        type Messaging = super::MessagingRust;

        #[qinvokable]
        fn init(self: Pin<&mut Messaging>);
        #[qinvokable]
        #[cxx_name = "sendMessage"]
        fn send_message(
            self: &Messaging,
            account_id: &QString,
            conv_id: &QString,
            text: &QString,
            reply_to: &QString,
            picked_json: &QString,
        );
        #[qinvokable]
        #[cxx_name = "editMessage"]
        fn edit_message(
            self: &Messaging,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
            text: &QString,
            picked_json: &QString,
        );
        #[qinvokable]
        #[cxx_name = "deleteMessage"]
        fn delete_message(
            self: &Messaging,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
        );
        #[qinvokable]
        fn react(
            self: &Messaging,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
            emoji: &QString,
            add: bool,
        );
        #[qinvokable]
        #[cxx_name = "searchPeople"]
        fn search_people(self: &Messaging, account_id: &QString, query: &QString);
        #[qinvokable]
        #[cxx_name = "clearPeople"]
        fn clear_people(self: &Messaging);
        #[qinvokable]
        #[cxx_name = "sendFile"]
        fn send_file(self: &Messaging, account_id: &QString, conv_id: &QString, path: &QString);
        #[qinvokable]
        #[cxx_name = "downloadAttachment"]
        fn download_attachment(
            self: &Messaging,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
            attachment_id: &QString,
            target: &QString,
        );
        #[qinvokable]
        #[cxx_name = "requestThumbnail"]
        fn request_thumbnail(
            self: &Messaging,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
            attachment_id: &QString,
        );
        /// The `data:` address of a preview (`""` while it is not there); the second
        /// argument is `thumbsRevision`, so a binding asks again when one arrived.
        #[qinvokable]
        #[cxx_name = "thumbnailUrl"]
        fn thumbnail_url(self: &Messaging, key: &QString, revision: i32) -> QString;
        #[qinvokable]
        #[cxx_name = "thumbnailKey"]
        fn thumbnail_key(
            self: &Messaging,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
            attachment_id: &QString,
        ) -> QString;
        #[qinvokable]
        #[cxx_name = "cancelTransfer"]
        fn cancel_transfer(self: &Messaging, id: i32);
        #[qinvokable]
        #[cxx_name = "dismissTransfer"]
        fn dismiss_transfer(self: &Messaging, id: i32);
        #[qinvokable]
        #[cxx_name = "saveDraft"]
        fn save_draft(
            self: &Messaging,
            account_id: &QString,
            conv_id: &QString,
            text: &QString,
            picked_json: &QString,
            reply_to: &QString,
        );
        #[qinvokable]
        #[cxx_name = "draftOf"]
        fn draft_of(self: &Messaging, account_id: &QString, conv_id: &QString) -> QString;
        /// `{"html","plain","lost":[{"kind","count"}],"formatted"}`: the text as the backend of
        /// the account will get it (see `docs/formatting.md`).
        #[qinvokable]
        #[cxx_name = "formatPreview"]
        fn format_preview(self: &Messaging, account_id: &QString, text: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "textForEdit"]
        fn text_for_edit(
            self: &Messaging,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
        ) -> QString;
        #[qinvokable]
        #[cxx_name = "flushDrafts"]
        fn flush_drafts(self: &Messaging);
    }

    impl cxx_qt::Threading for Messaging {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{MessageCommand, MessagingView};

#[derive(Default)]
pub struct MessagingRust {
    caps_json: QString,
    transfers_json: QString,
    thumbs_revision: i32,
    people_json: QString,
    people_query: QString,
    drafts_status: QString,
    draft_keys_json: QString,
}

fn send(c: MessageCommand) {
    if let Some(core) = super::core() {
        core.message(c);
    }
}

fn q(v: &str) -> QString {
    QString::from(v)
}

fn s(v: &QString) -> String {
    v.to_string()
}

impl qobject::Messaging {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh);
        self.refresh();
    }

    fn refresh(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v: MessagingView = core.messaging_view();
        self.as_mut().set_caps_json(q(&v.caps_json));
        self.as_mut().set_transfers_json(q(&v.transfers_json));
        self.as_mut().set_thumbs_revision(v.thumbs_revision);
        self.as_mut().set_people_json(q(&v.people_json));
        self.as_mut().set_people_query(q(&v.people_query));
        self.as_mut().set_drafts_status(q(&v.drafts_status));
        self.as_mut().set_draft_keys_json(q(&v.draft_keys_json));
    }

    pub fn send_message(
        &self,
        account_id: &QString,
        conv_id: &QString,
        text: &QString,
        reply_to: &QString,
        picked_json: &QString,
    ) {
        send(MessageCommand::Send {
            account: s(account_id),
            conversation: s(conv_id),
            text: s(text),
            reply_to: s(reply_to),
            picked_json: s(picked_json),
        });
    }

    pub fn edit_message(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
        text: &QString,
        picked_json: &QString,
    ) {
        send(MessageCommand::Edit {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
            text: s(text),
            picked_json: s(picked_json),
        });
    }

    pub fn delete_message(&self, account_id: &QString, conv_id: &QString, message_id: &QString) {
        send(MessageCommand::Delete {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
        });
    }

    pub fn react(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
        emoji: &QString,
        add: bool,
    ) {
        send(MessageCommand::React {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
            emoji: s(emoji),
            add,
        });
    }

    pub fn search_people(&self, account_id: &QString, query: &QString) {
        send(MessageCommand::SearchPeople {
            account: s(account_id),
            query: s(query),
        });
    }

    pub fn clear_people(&self) {
        send(MessageCommand::ClearPeople);
    }

    pub fn send_file(&self, account_id: &QString, conv_id: &QString, path: &QString) {
        send(MessageCommand::SendFile {
            account: s(account_id),
            conversation: s(conv_id),
            path: s(path),
        });
    }

    pub fn download_attachment(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
        attachment_id: &QString,
        target: &QString,
    ) {
        send(MessageCommand::Download {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
            attachment: s(attachment_id),
            target: s(target),
        });
    }

    pub fn request_thumbnail(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
        attachment_id: &QString,
    ) {
        send(MessageCommand::Thumbnail {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
            attachment: s(attachment_id),
        });
    }

    pub fn thumbnail_url(&self, key: &QString, _revision: i32) -> QString {
        super::core().map_or_else(QString::default, |c| q(&c.thumbnail_url(&s(key))))
    }

    pub fn thumbnail_key(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
        attachment_id: &QString,
    ) -> QString {
        q(&crate::core::file_key(
            &s(account_id),
            &s(conv_id),
            &s(message_id),
            &s(attachment_id),
        ))
    }

    pub fn cancel_transfer(&self, id: i32) {
        if let Ok(id) = u64::try_from(id) {
            send(MessageCommand::CancelTransfer(id));
        }
    }

    pub fn dismiss_transfer(&self, id: i32) {
        if let Ok(id) = u64::try_from(id) {
            send(MessageCommand::DismissTransfer(id));
        }
    }

    pub fn save_draft(
        &self,
        account_id: &QString,
        conv_id: &QString,
        text: &QString,
        picked_json: &QString,
        reply_to: &QString,
    ) {
        send(MessageCommand::SaveDraft {
            account: s(account_id),
            conversation: s(conv_id),
            text: s(text),
            picked_json: s(picked_json),
            reply_to: s(reply_to),
        });
    }

    pub fn draft_of(&self, account_id: &QString, conv_id: &QString) -> QString {
        super::core().map_or_else(QString::default, |c| {
            q(&c.draft_of(&s(account_id), &s(conv_id)))
        })
    }

    pub fn format_preview(&self, account_id: &QString, text: &QString) -> QString {
        super::core().map_or_else(QString::default, |c| {
            q(&c.format_preview(&s(account_id), &s(text)))
        })
    }

    pub fn text_for_edit(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
    ) -> QString {
        super::core().map_or_else(QString::default, |c| {
            q(&c.text_for_edit(&s(account_id), &s(conv_id), &s(message_id)))
        })
    }

    pub fn flush_drafts(&self) {
        send(MessageCommand::FlushDrafts);
    }
}
