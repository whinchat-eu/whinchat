//! The QObject `Comfort`, a QML singleton: the emoji used last, the conversations muted on
//! this computer, and the actions "mute for a time" and "mark as unread". Like `App` it owns
//! no state; it mirrors `Core::comfort_view`.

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
        #[qproperty(QString, recent_emoji_json, cxx_name = "recentEmojiJson")]
        #[qproperty(QString, mutes_json, cxx_name = "mutesJson")]
        type Comfort = super::ComfortRust;

        #[qinvokable]
        fn init(self: Pin<&mut Comfort>);
        #[qinvokable]
        #[cxx_name = "muteChat"]
        fn mute_chat(self: &Comfort, account_id: &QString, conv_id: &QString, how: &QString);
        #[qinvokable]
        #[cxx_name = "clearMutes"]
        fn clear_mutes(self: &Comfort);
        #[qinvokable]
        #[cxx_name = "markUnread"]
        fn mark_unread(self: &Comfort, account_id: &QString, conv_id: &QString, unread: bool);
        #[qinvokable]
        #[cxx_name = "markAllRead"]
        fn mark_all_read(
            self: &Comfort,
            account_id: &QString,
            area_id: &QString,
            space_id: &QString,
        );
        #[qinvokable]
        #[cxx_name = "emojiUsed"]
        fn emoji_used(self: &Comfort, emoji: &QString);
    }

    impl cxx_qt::Threading for Comfort {}
}

use core::pin::Pin;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::{ComfortCommand, Command};

#[derive(Default)]
pub struct ComfortRust {
    recent_emoji_json: QString,
    mutes_json: QString,
}

fn send(c: ComfortCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Comfort(c));
    }
}

impl qobject::Comfort {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh);
        self.refresh();
    }

    fn refresh(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v = core.comfort_view();
        self.as_mut()
            .set_recent_emoji_json(QString::from(v.recent_emoji_json.as_str()));
        self.as_mut()
            .set_mutes_json(QString::from(v.mutes_json.as_str()));
    }

    pub fn mute_chat(&self, account_id: &QString, conv_id: &QString, how: &QString) {
        send(ComfortCommand::Mute {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
            how: how.to_string(),
        });
    }

    pub fn clear_mutes(&self) {
        send(ComfortCommand::ClearMutes);
    }

    pub fn mark_unread(&self, account_id: &QString, conv_id: &QString, unread: bool) {
        send(ComfortCommand::MarkUnread {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
            unread,
        });
    }

    pub fn mark_all_read(&self, account_id: &QString, area_id: &QString, space_id: &QString) {
        send(ComfortCommand::MarkAllRead {
            account: account_id.to_string(),
            area: area_id.to_string(),
            space: space_id.to_string(),
        });
    }

    pub fn emoji_used(&self, emoji: &QString) {
        send(ComfortCommand::EmojiUsed(emoji.to_string()));
    }
}
