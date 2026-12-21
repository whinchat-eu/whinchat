//! The QObject `Convo`, a QML singleton beside `App`: the "@ me" list, the pinned messages, the
//! thread panel and polls. Like `App` it owns no state; it mirrors `Core::convo_view` and sends
//! the person's actions as commands (see `docs/conversations.md`).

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
        #[qproperty(i32, revision)]
        #[qproperty(i32, mentions_count, cxx_name = "mentionsCount")]
        #[qproperty(QString, mentions_json, cxx_name = "mentionsJson")]
        #[qproperty(QString, pinned_json, cxx_name = "pinnedJson")]
        #[qproperty(QString, thread_json, cxx_name = "threadJson")]
        type Convo = super::ConvoRust;

        #[qinvokable]
        fn init(self: Pin<&mut Convo>);

        /// The "@ me" view was shown or closed.
        #[qinvokable]
        #[cxx_name = "mentionsOpen"]
        fn mentions_open(self: &Convo);
        #[qinvokable]
        #[cxx_name = "mentionsClose"]
        fn mentions_close(self: &Convo);
        /// Marks mentions seen: of a conversation, of an account (empty `conv_id`), of all
        /// accounts (both empty).
        #[qinvokable]
        #[cxx_name = "mentionsSeen"]
        fn mentions_seen(self: &Convo, account_id: &QString, conv_id: &QString);

        #[qinvokable]
        fn pin(self: &Convo, account_id: &QString, conv_id: &QString, message_id: &QString);
        #[qinvokable]
        fn unpin(self: &Convo, account_id: &QString, conv_id: &QString, message_id: &QString);
        #[qinvokable]
        #[cxx_name = "pinsLoad"]
        fn pins_load(self: &Convo, account_id: &QString, conv_id: &QString);

        #[qinvokable]
        #[cxx_name = "threadOpen"]
        fn thread_open(self: &Convo, account_id: &QString, conv_id: &QString, root_id: &QString);
        #[qinvokable]
        #[cxx_name = "threadClose"]
        fn thread_close(self: &Convo);
        #[qinvokable]
        #[cxx_name = "sendInThread"]
        fn send_in_thread(
            self: &Convo,
            account_id: &QString,
            conv_id: &QString,
            root_id: &QString,
            text: &QString,
            picked_json: &QString,
        );

        /// `options_json` is a JSON array of texts.
        #[qinvokable]
        #[cxx_name = "pollCreate"]
        fn poll_create(
            self: &Convo,
            account_id: &QString,
            conv_id: &QString,
            question: &QString,
            options_json: &QString,
            multiple: bool,
        );
        /// `options_json` is a JSON array of option ids; empty withdraws the vote.
        #[qinvokable]
        #[cxx_name = "pollVote"]
        fn poll_vote(
            self: &Convo,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
            options_json: &QString,
        );
        #[qinvokable]
        #[cxx_name = "pollClose"]
        fn poll_close(self: &Convo, account_id: &QString, conv_id: &QString, message_id: &QString);
    }

    impl cxx_qt::Threading for Convo {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{Command, ConvoCommand, ConvoView};

#[derive(Default)]
pub struct ConvoRust {
    revision: i32,
    mentions_count: i32,
    mentions_json: QString,
    pinned_json: QString,
    thread_json: QString,
}

fn send(c: ConvoCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Convo(c));
    }
}

fn q(v: &str) -> QString {
    QString::from(v)
}

fn s(v: &QString) -> String {
    v.to_string()
}

/// A JSON array of texts from QML; anything else is an empty list.
fn texts(v: &QString) -> Vec<String> {
    crate::core::convo::texts_of(&v.to_string())
}

impl qobject::Convo {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh);
        self.refresh();
    }

    fn refresh(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v: ConvoView = core.convo_view();
        self.as_mut().set_revision(v.revision);
        self.as_mut().set_mentions_count(v.mentions_count);
        self.as_mut().set_mentions_json(q(&v.mentions_json));
        self.as_mut().set_pinned_json(q(&v.pinned_json));
        self.as_mut().set_thread_json(q(&v.thread_json));
    }

    pub fn mentions_open(&self) {
        send(ConvoCommand::MentionsOpen);
    }

    pub fn mentions_close(&self) {
        send(ConvoCommand::MentionsClose);
    }

    pub fn mentions_seen(&self, account_id: &QString, conv_id: &QString) {
        send(ConvoCommand::MentionsSeen {
            account: s(account_id),
            conversation: s(conv_id),
        });
    }

    pub fn pin(&self, account_id: &QString, conv_id: &QString, message_id: &QString) {
        send(ConvoCommand::Pin {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
        });
    }

    pub fn unpin(&self, account_id: &QString, conv_id: &QString, message_id: &QString) {
        send(ConvoCommand::Unpin {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
        });
    }

    pub fn pins_load(&self, account_id: &QString, conv_id: &QString) {
        send(ConvoCommand::PinsLoad {
            account: s(account_id),
            conversation: s(conv_id),
        });
    }

    pub fn thread_open(&self, account_id: &QString, conv_id: &QString, root_id: &QString) {
        send(ConvoCommand::ThreadOpen {
            account: s(account_id),
            conversation: s(conv_id),
            root: s(root_id),
        });
    }

    pub fn thread_close(&self) {
        send(ConvoCommand::ThreadClose);
    }

    pub fn send_in_thread(
        &self,
        account_id: &QString,
        conv_id: &QString,
        root_id: &QString,
        text: &QString,
        picked_json: &QString,
    ) {
        send(ConvoCommand::SendInThread {
            account: s(account_id),
            conversation: s(conv_id),
            root: s(root_id),
            text: s(text),
            picked_json: s(picked_json),
        });
    }

    pub fn poll_create(
        &self,
        account_id: &QString,
        conv_id: &QString,
        question: &QString,
        options_json: &QString,
        multiple: bool,
    ) {
        send(ConvoCommand::PollCreate {
            account: s(account_id),
            conversation: s(conv_id),
            question: s(question),
            options: texts(options_json),
            multiple,
        });
    }

    pub fn poll_vote(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
        options_json: &QString,
    ) {
        send(ConvoCommand::PollVote {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
            options: texts(options_json),
        });
    }

    pub fn poll_close(&self, account_id: &QString, conv_id: &QString, message_id: &QString) {
        send(ConvoCommand::PollClose {
            account: s(account_id),
            conversation: s(conv_id),
            message: s(message_id),
        });
    }
}
