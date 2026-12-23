//! The QObject `Pgp`, a QML singleton beside `App`: the keys, the settings and the dialogs
//! of the OpenPGP messages (EXPERIMENTAL, off by default). Like `App` it owns no state; it
//! mirrors `Core::pgp_view_json` and hands the person's actions to the module in the core.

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
        #[qproperty(bool, enabled)]
        #[qproperty(QString, view_json, cxx_name = "viewJson")]
        type Pgp = super::PgpRust;

        #[qinvokable]
        fn init(self: Pin<&mut Pgp>);
        #[qinvokable]
        #[cxx_name = "switchOn"]
        fn switch_on(self: &Pgp, on: bool);
        /// `kind`: `public`, `secret` or `agent`.
        #[qinvokable]
        #[cxx_name = "importFile"]
        fn import_file(self: &Pgp, path: &QString, kind: &QString);
        #[qinvokable]
        #[cxx_name = "importText"]
        fn import_text(self: &Pgp, text: &QString, kind: &QString);
        #[qinvokable]
        #[cxx_name = "fetchWkd"]
        fn fetch_wkd(self: &Pgp, address: &QString);
        #[qinvokable]
        #[cxx_name = "fetchKeyserver"]
        fn fetch_keyserver(self: &Pgp, query: &QString);
        #[qinvokable]
        #[cxx_name = "setTrust"]
        fn set_trust(self: &Pgp, fingerprint: &QString, verified: bool);
        #[qinvokable]
        #[cxx_name = "removeContact"]
        fn remove_contact(self: &Pgp, fingerprint: &QString);
        #[qinvokable]
        #[cxx_name = "removeOwn"]
        fn remove_own(self: &Pgp, fingerprint: &QString);
        #[qinvokable]
        #[cxx_name = "setOwnKey"]
        fn set_own_key(self: &Pgp, fingerprint: &QString);
        /// `how`: `reject`, `replace` or `keep-both`.
        #[qinvokable]
        fn resolve(self: &Pgp, new_fingerprint: &QString, how: &QString);
        /// `recipients_json` is a JSON array of fingerprints; `sign`: `default`, `on` or `off`.
        #[qinvokable]
        #[cxx_name = "setConversation"]
        fn set_conversation(
            self: &Pgp,
            conversation: &QString,
            enabled: bool,
            recipients_json: &QString,
            sign: &QString,
        );
        #[qinvokable]
        #[cxx_name = "setSignDefault"]
        fn set_sign_default(self: &Pgp, on: bool);
        #[qinvokable]
        #[cxx_name = "setAgentLoopback"]
        fn set_agent_loopback(self: &Pgp, on: bool);
        #[qinvokable]
        #[cxx_name = "setWkd"]
        fn set_wkd(self: &Pgp, on: bool);
        #[qinvokable]
        #[cxx_name = "setKeyserver"]
        fn set_keyserver(self: &Pgp, enabled: bool, url: &QString, kind: &QString);
        #[qinvokable]
        #[cxx_name = "provideSecret"]
        fn provide_secret(self: &Pgp, fingerprint: &QString, secret: &QString);
        #[qinvokable]
        #[cxx_name = "useToken"]
        fn use_token(self: &Pgp, hash: &QString);
        #[qinvokable]
        #[cxx_name = "cancelPrompt"]
        fn cancel_prompt(self: &Pgp);
        #[qinvokable]
        #[cxx_name = "dismissNotice"]
        fn dismiss_notice(self: &Pgp);
        #[qinvokable]
        #[cxx_name = "lockKeys"]
        fn lock_keys(self: &Pgp);
        #[qinvokable]
        #[cxx_name = "unlockKeys"]
        fn unlock_keys(self: &Pgp);
        /// The stored key list was lost: go on with an empty one (`status` `missing`).
        #[qinvokable]
        #[cxx_name = "startEmptyList"]
        fn start_empty_list(self: &Pgp);
        // ---- key management (docs/keys-and-trust.md) ----
        /// `level`: `unknown`, `seen`, `verified` or `blocked`.
        #[qinvokable]
        #[cxx_name = "setTrustLevel"]
        fn set_trust_level(self: &Pgp, fingerprint: &QString, level: &QString);
        #[qinvokable]
        #[cxx_name = "publicKeyText"]
        fn public_key_text(self: &Pgp, fingerprint: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "exportPublicFile"]
        fn export_public_file(self: &Pgp, fingerprint: &QString, path: &QString);
        #[qinvokable]
        #[cxx_name = "generateKey"]
        fn generate_key(self: &Pgp, user_id: &QString, passphrase: &QString, days: i32);
        #[qinvokable]
        #[cxx_name = "renewKey"]
        fn renew_key(self: &Pgp, fingerprint: &QString, passphrase: &QString, days: i32);
        #[qinvokable]
        #[cxx_name = "revokeKey"]
        fn revoke_key(self: &Pgp, fingerprint: &QString, passphrase: &QString);
        #[qinvokable]
        #[cxx_name = "applyRevocation"]
        fn apply_revocation(self: &Pgp, text: &QString);
        #[qinvokable]
        #[cxx_name = "applyRevocationFile"]
        fn apply_revocation_file(self: &Pgp, path: &QString);
        #[qinvokable]
        #[cxx_name = "backupKey"]
        fn backup_key(
            self: &Pgp,
            fingerprint: &QString,
            path: &QString,
            passphrase: &QString,
            key_passphrase: &QString,
        );
        #[qinvokable]
        #[cxx_name = "restoreKey"]
        fn restore_key(self: &Pgp, path: &QString, passphrase: &QString, cost_agreed: bool);
        /// 0: the backup file opens without a question; more: the MiB its key needs, to be
        /// allowed first; -1: refused (more than 1 GiB). Reads the header only.
        #[qinvokable]
        #[cxx_name = "backupCost"]
        fn backup_cost(self: &Pgp, path: &QString) -> i32;
        /// `{payload, rows}` of the QR code of a key, or empty.
        #[qinvokable]
        #[cxx_name = "qrJson"]
        fn qr_json(self: &Pgp, fingerprint: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "checkPayload"]
        fn check_payload(self: &Pgp, text: &QString);
        #[qinvokable]
        #[cxx_name = "checkPayloadFile"]
        fn check_payload_file(self: &Pgp, path: &QString);
        /// Synthetic keys for the demo pictures; does nothing outside a demo run.
        #[qinvokable]
        #[cxx_name = "seedDemo"]
        fn seed_demo(self: &Pgp);
    }

    impl cxx_qt::Threading for Pgp {}
}

use core::pin::Pin;
use std::sync::Arc;

use cxx_qt::Threading;
use cxx_qt_lib::QString;

use crate::core::pgp::{ImportKind, Pgp as Service};

#[derive(Default)]
pub struct PgpRust {
    enabled: bool,
    view_json: QString,
}

fn service() -> Option<Arc<Service>> {
    super::core().map(|c| c.pgp())
}

impl qobject::Pgp {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh_view);
        self.refresh_view();
    }

    fn refresh_view(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let enabled = core.pgp().enabled();
        let json = core.pgp_view_json();
        self.as_mut().set_enabled(enabled);
        self.as_mut().set_view_json(QString::from(&json));
    }

    pub fn switch_on(&self, on: bool) {
        if let Some(p) = service() {
            p.set_enabled(on);
        }
    }

    pub fn import_file(&self, path: &QString, kind: &QString) {
        if let (Some(p), Some(k)) = (service(), ImportKind::parse(&kind.to_string())) {
            p.import_file(&path.to_string(), k);
        }
    }

    pub fn import_text(&self, text: &QString, kind: &QString) {
        if let (Some(p), Some(k)) = (service(), ImportKind::parse(&kind.to_string())) {
            p.import_text(&text.to_string(), k);
        }
    }

    pub fn fetch_wkd(&self, address: &QString) {
        if let Some(p) = service() {
            p.fetch_wkd(&address.to_string());
        }
    }

    pub fn fetch_keyserver(&self, query: &QString) {
        if let Some(p) = service() {
            p.fetch_keyserver(&query.to_string());
        }
    }

    pub fn set_trust(&self, fingerprint: &QString, verified: bool) {
        if let Some(p) = service() {
            p.set_trust(&fingerprint.to_string(), verified);
        }
    }

    pub fn remove_contact(&self, fingerprint: &QString) {
        if let Some(p) = service() {
            p.remove_contact(&fingerprint.to_string());
        }
    }

    pub fn remove_own(&self, fingerprint: &QString) {
        if let Some(p) = service() {
            p.remove_own(&fingerprint.to_string());
        }
    }

    pub fn set_own_key(&self, fingerprint: &QString) {
        if let Some(p) = service() {
            p.set_own_key(&fingerprint.to_string());
        }
    }

    pub fn resolve(&self, new_fingerprint: &QString, how: &QString) {
        if let Some(p) = service() {
            p.resolve(&new_fingerprint.to_string(), &how.to_string());
        }
    }

    pub fn set_conversation(
        &self,
        conversation: &QString,
        enabled: bool,
        recipients_json: &QString,
        sign: &QString,
    ) {
        let Some(p) = service() else { return };
        let list: Vec<String> =
            serde_json::from_str(&recipients_json.to_string()).unwrap_or_default();
        let sign = match sign.to_string().as_str() {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        };
        p.set_conv(&conversation.to_string(), enabled, &list, sign);
    }

    pub fn set_sign_default(&self, on: bool) {
        if let Some(p) = service() {
            p.set_sign_default(on);
        }
    }

    pub fn set_agent_loopback(&self, on: bool) {
        if let Some(p) = service() {
            p.set_agent_loopback(on);
        }
    }

    pub fn set_wkd(&self, on: bool) {
        if let Some(p) = service() {
            p.set_wkd_enabled(on);
        }
    }

    pub fn set_keyserver(&self, enabled: bool, url: &QString, kind: &QString) {
        if let Some(p) = service() {
            p.set_keyserver(enabled, &url.to_string(), &kind.to_string());
        }
    }

    pub fn provide_secret(&self, fingerprint: &QString, secret: &QString) {
        if let Some(p) = service() {
            p.provide_secret(&fingerprint.to_string(), &secret.to_string());
        }
    }

    pub fn use_token(&self, hash: &QString) {
        if let Some(p) = service() {
            p.use_token(&hash.to_string());
        }
    }

    pub fn cancel_prompt(&self) {
        if let Some(p) = service() {
            p.cancel_prompt();
        }
    }

    pub fn dismiss_notice(&self) {
        if let Some(p) = service() {
            p.dismiss_notice();
        }
    }

    pub fn lock_keys(&self) {
        if let Some(p) = service() {
            p.lock_keys();
        }
    }

    pub fn unlock_keys(&self) {
        if let Some(p) = service() {
            p.unlock_keys();
        }
    }

    pub fn start_empty_list(&self) {
        if let Some(p) = service() {
            p.start_empty_list();
        }
    }

    pub fn set_trust_level(&self, fingerprint: &QString, level: &QString) {
        if let Some(p) = service() {
            p.set_trust_level(&fingerprint.to_string(), &level.to_string());
        }
    }

    pub fn public_key_text(&self, fingerprint: &QString) -> QString {
        service().map_or_else(QString::default, |p| {
            QString::from(&p.public_key_text(&fingerprint.to_string()))
        })
    }

    pub fn export_public_file(&self, fingerprint: &QString, path: &QString) {
        if let Some(p) = service() {
            p.export_public_file(&fingerprint.to_string(), &path.to_string());
        }
    }

    pub fn generate_key(&self, user_id: &QString, passphrase: &QString, days: i32) {
        if let Some(p) = service() {
            p.generate_key(
                &user_id.to_string(),
                &passphrase.to_string(),
                u32::try_from(days).unwrap_or(u32::MAX),
            );
        }
    }

    pub fn renew_key(&self, fingerprint: &QString, passphrase: &QString, days: i32) {
        if let Some(p) = service() {
            p.renew_key(
                &fingerprint.to_string(),
                &passphrase.to_string(),
                u32::try_from(days).unwrap_or(u32::MAX),
            );
        }
    }

    pub fn revoke_key(&self, fingerprint: &QString, passphrase: &QString) {
        if let Some(p) = service() {
            p.revoke_key(&fingerprint.to_string(), &passphrase.to_string());
        }
    }

    pub fn apply_revocation(&self, text: &QString) {
        if let Some(p) = service() {
            p.apply_revocation(text.to_string().as_bytes());
        }
    }

    pub fn apply_revocation_file(&self, path: &QString) {
        if let Some(p) = service() {
            p.apply_revocation_file(&path.to_string());
        }
    }

    pub fn backup_key(
        &self,
        fingerprint: &QString,
        path: &QString,
        passphrase: &QString,
        key_passphrase: &QString,
    ) {
        if let Some(p) = service() {
            p.backup_key(
                &fingerprint.to_string(),
                &path.to_string(),
                &passphrase.to_string(),
                &key_passphrase.to_string(),
            );
        }
    }

    pub fn restore_key(&self, path: &QString, passphrase: &QString, cost_agreed: bool) {
        if let Some(p) = service() {
            p.restore_key(&path.to_string(), &passphrase.to_string(), cost_agreed);
        }
    }

    pub fn backup_cost(&self, path: &QString) -> i32 {
        i32::try_from(Service::backup_cost(&path.to_string())).unwrap_or(-1)
    }

    pub fn qr_json(&self, fingerprint: &QString) -> QString {
        service().map_or_else(QString::default, |p| {
            QString::from(&p.qr_json(&fingerprint.to_string()))
        })
    }

    pub fn check_payload(&self, text: &QString) {
        if let Some(p) = service() {
            p.check_payload(&text.to_string());
        }
    }

    pub fn check_payload_file(&self, path: &QString) {
        if let Some(p) = service() {
            p.check_payload_file(&path.to_string());
        }
    }

    pub fn seed_demo(&self) {
        if let Some(p) = service() {
            p.seed_demo();
        }
    }
}
