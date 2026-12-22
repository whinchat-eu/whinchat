//! The QObject `Calls`, a QML singleton beside `App`: the calls that exist, the log of the calls
//! that are over, what the policy and the person's choices say about calls, and the actions
//! (accept, decline, hang up, mute, camera, share the screen, start). Like `App` it owns no state:
//! it mirrors `Core::calls_view` (`docs/gui-contract.md`, `docs/calls.md`).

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
        /// Grows with every change of the calls and the log.
        #[qproperty(i32, revision)]
        #[qproperty(QString, calls_json, cxx_name = "callsJson")]
        #[qproperty(QString, log_json, cxx_name = "logJson")]
        /// `[{account, conversation, kind, peer, what, atMs}]`: hints about calls on services where
        /// this program cannot take part (newest first). Nothing to accept or decline.
        #[qproperty(QString, notices_json, cxx_name = "noticesJson")]
        #[qproperty(QString, rules_json, cxx_name = "rulesJson")]
        /// `{accountId: {name, color, abbr}}` for the accounts of the calls and the log.
        #[qproperty(QString, accounts_json, cxx_name = "accountsJson")]
        /// Incoming calls that ring out loud, those the rules held back, and the missed calls
        /// nobody has looked at.
        #[qproperty(i32, ringing)]
        #[qproperty(i32, held_back, cxx_name = "heldBack")]
        #[qproperty(i32, missed_unseen, cxx_name = "missedUnseen")]
        type Calls = super::CallsRust;

        #[qinvokable]
        fn init(self: Pin<&mut Calls>);
        /// Rings a conversation; `kind` is `audio` or `video`.
        #[qinvokable]
        fn start(self: &Calls, account_id: &QString, conv_id: &QString, kind: &QString);
        /// Answers; `kind` is what this side sends (`audio` answers a video call with sound only).
        #[qinvokable]
        fn accept(self: &Calls, account_id: &QString, call_id: &QString, kind: &QString);
        #[qinvokable]
        fn decline(self: &Calls, account_id: &QString, call_id: &QString);
        #[qinvokable]
        fn hangup(self: &Calls, account_id: &QString, call_id: &QString);
        /// Stops the ring tone of a ringing call (Esc in the ring window).
        #[qinvokable]
        fn silence(self: &Calls, account_id: &QString, call_id: &QString);
        #[qinvokable]
        #[cxx_name = "setMute"]
        fn set_mute(self: &Calls, account_id: &QString, call_id: &QString, muted: bool);
        #[qinvokable]
        #[cxx_name = "setVideo"]
        fn set_video(self: &Calls, account_id: &QString, call_id: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "setScreenShare"]
        fn set_screen_share(self: &Calls, account_id: &QString, call_id: &QString, on: bool);
        /// The missed calls of an account (`""`: all) were looked at.
        #[qinvokable]
        #[cxx_name = "markSeen"]
        fn mark_seen(self: &Calls, account_id: &QString);
        /// One choice of the page "Calls" (`ringSound`, `ringVolume`, `notify`), value as text.
        #[qinvokable]
        #[cxx_name = "setPref"]
        fn set_pref(self: &Calls, key: &QString, value: &QString);
        /// The newest picture of the other side as a `data:image/bmp` URL, `""` for none. The
        /// last argument only makes a binding ask again.
        /// `direct`, `group` or `""`: what kind of conversation this is, for the call buttons.
        #[qinvokable]
        #[cxx_name = "kindOf"]
        fn kind_of(self: &Calls, account_id: &QString, conv_id: &QString, revision: i32)
        -> QString;
        #[qinvokable]
        #[cxx_name = "frameUrl"]
        fn frame_url(self: &Calls, account_id: &QString, call_id: &QString, tick: i32) -> QString;
    }

    impl cxx_qt::Threading for Calls {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;
use whinchat_protocol::CallKind;

use crate::core::{CallCommand, Command};

#[derive(Default)]
pub struct CallsRust {
    revision: i32,
    calls_json: QString,
    log_json: QString,
    notices_json: QString,
    rules_json: QString,
    accounts_json: QString,
    ringing: i32,
    held_back: i32,
    missed_unseen: i32,
}

fn send(c: CallCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Call(c));
    }
}

fn kind_of(text: &QString) -> CallKind {
    if text.to_string() == "video" {
        CallKind::Video
    } else {
        CallKind::Audio
    }
}

impl qobject::Calls {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh);
        self.refresh();
    }

    fn refresh(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v = core.calls_view();
        let (ringing, held_back, missed) = v.counts();
        self.as_mut()
            .set_calls_json(QString::from(v.calls_json().as_str()));
        self.as_mut()
            .set_log_json(QString::from(v.log_json().as_str()));
        self.as_mut()
            .set_notices_json(QString::from(v.notices_json().as_str()));
        self.as_mut()
            .set_rules_json(QString::from(v.rules_json().as_str()));
        self.as_mut()
            .set_accounts_json(QString::from(v.accounts_json().as_str()));
        self.as_mut().set_ringing(ringing);
        self.as_mut().set_held_back(held_back);
        self.as_mut().set_missed_unseen(missed);
        // Last: a binding on the counts or the lists sees a revision that is already current.
        self.as_mut().set_revision(v.revision);
    }

    pub fn start(&self, account_id: &QString, conv_id: &QString, kind: &QString) {
        send(CallCommand::Start {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
            kind: kind_of(kind),
        });
    }

    pub fn accept(&self, account_id: &QString, call_id: &QString, kind: &QString) {
        send(CallCommand::Accept {
            account: account_id.to_string(),
            call: call_id.to_string(),
            kind: kind_of(kind),
        });
    }

    pub fn decline(&self, account_id: &QString, call_id: &QString) {
        send(CallCommand::Decline {
            account: account_id.to_string(),
            call: call_id.to_string(),
        });
    }

    pub fn hangup(&self, account_id: &QString, call_id: &QString) {
        send(CallCommand::Hangup {
            account: account_id.to_string(),
            call: call_id.to_string(),
        });
    }

    pub fn silence(&self, account_id: &QString, call_id: &QString) {
        send(CallCommand::Silence {
            account: account_id.to_string(),
            call: call_id.to_string(),
        });
    }

    pub fn set_mute(&self, account_id: &QString, call_id: &QString, muted: bool) {
        send(CallCommand::SetMute {
            account: account_id.to_string(),
            call: call_id.to_string(),
            muted,
        });
    }

    pub fn set_video(&self, account_id: &QString, call_id: &QString, on: bool) {
        send(CallCommand::SetVideo {
            account: account_id.to_string(),
            call: call_id.to_string(),
            enabled: on,
        });
    }

    pub fn set_screen_share(&self, account_id: &QString, call_id: &QString, on: bool) {
        send(CallCommand::SetScreenShare {
            account: account_id.to_string(),
            call: call_id.to_string(),
            enabled: on,
        });
    }

    pub fn mark_seen(&self, account_id: &QString) {
        send(CallCommand::MarkSeen {
            account: account_id.to_string(),
        });
    }

    pub fn set_pref(&self, key: &QString, value: &QString) {
        send(CallCommand::SetPref {
            key: key.to_string(),
            value: value.to_string(),
        });
    }

    pub fn kind_of(&self, account_id: &QString, conv_id: &QString, _revision: i32) -> QString {
        super::core().map_or_else(QString::default, |c| {
            QString::from(c.call_conversation_kind(&account_id.to_string(), &conv_id.to_string()))
        })
    }

    pub fn frame_url(&self, account_id: &QString, call_id: &QString, _tick: i32) -> QString {
        super::core().map_or_else(QString::default, |c| {
            QString::from(
                c.call_frame_url(&account_id.to_string(), &call_id.to_string())
                    .as_str(),
            )
        })
    }
}
