//! The encrypted settings file and the preview of an import, on the hub's side: writing an
//! age file under a passphrase, opening one, and the sections the person switches on or off
//! before applying. The passphrase lives only in a [`Passphrase`] (wiped when dropped); the
//! decrypted text is wiped after it was parsed. See `docs/backup.md`.

use std::path::PathBuf;
use std::sync::Arc;

use super::{Inner, State, backup, lock};
use crate::core::agefile::{self, Passphrase};

impl Inner {
    /// What importing `pending` changes with the sections that are on.
    pub(super) fn selected_plan(&self, pending: &backup::Pending) -> backup::Plan {
        let settings = lock(&self.saved).clone();
        let store = self.read(State::store_data);
        let chosen = backup::select(&pending.parsed, (&settings, &store), pending.sections);
        self.import_plan(&chosen)
    }

    /// Shows the preview of a file that was read, all sections on, and keeps it for `apply`.
    pub(super) fn show_preview(&self, name: &str, parsed: backup::Parsed, info: backup::FileInfo) {
        let pending = backup::Pending {
            name: name.to_string(),
            parsed,
            info,
            sections: backup::Sections::default(),
        };
        self.render_preview(&pending);
        *lock(&self.pending_import) = Some(pending);
    }

    fn render_preview(&self, pending: &backup::Pending) {
        let whole = self.import_plan(&pending.parsed);
        let plan = self.selected_plan(pending);
        let extra = backup::Extra {
            info: &pending.info,
            sections: pending.sections,
            available: whole.per_group(),
        };
        let can_undo = lock(&self.undo).is_some();
        let json = backup::view_json_with(
            "preview",
            None,
            &pending.name,
            Some(&plan),
            can_undo,
            Some(&extra),
        );
        self.update(|s| s.set_backup_json(json));
    }

    /// One section of the preview was switched on or off.
    pub(super) fn set_import_section(&self, name: &str, on: bool) {
        let mut guard = lock(&self.pending_import);
        let Some(pending) = guard.as_mut() else {
            return;
        };
        if pending.sections.set(name, on) {
            let pending = pending.clone();
            drop(guard);
            self.render_preview(&pending);
        }
    }

    pub(super) fn export_settings_encrypted(
        self: &Arc<Self>,
        path: String,
        passphrase: Passphrase,
    ) {
        let inner = self.clone();
        self.spawn(async move {
            let name = Self::file_name(&path);
            let target = PathBuf::from(&path);
            if !target.is_absolute() {
                return inner.backup_view("failed", Some(backup::Error::Write), &name, None);
            }
            let settings = lock(&inner.saved).clone();
            let store = inner.read(State::store_data);
            let done = inner
                .rt
                .spawn_blocking(move || {
                    let bytes = backup::export_encrypted(&settings, &store, &passphrase)?;
                    crate::core::fsutil::write_private_atomic(&target, &bytes)
                        .map_err(|_| backup::Error::Write)
                })
                .await;
            match done {
                Ok(Ok(())) => inner.backup_view("exported-encrypted", None, &name, None),
                Ok(Err(e)) => inner.backup_view("failed", Some(e), &name, None),
                Err(_) => inner.backup_view("failed", Some(backup::Error::Write), &name, None),
            }
        });
    }

    /// Asks for the passphrase of the encrypted file `bytes`. `costMib` in the view is the
    /// memory its key needs when that is more than 256 MiB (the dialog asks to allow it), else 0.
    pub(super) fn passphrase_view(&self, name: &str, bytes: &[u8], error: Option<backup::Error>) {
        let cost = agefile::parse_header(bytes).map_or(0, |h| agefile::import_cost(h.log_n));
        let can_undo = lock(&self.undo).is_some();
        let json = backup::view_json("passphrase", error, name, None, can_undo);
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
        v["costMib"] = cost.max(0).into();
        self.update(|s| s.set_backup_json(v.to_string()));
    }

    /// The passphrase for the encrypted file that waits: opens it and shows the preview. A wrong
    /// passphrase asks again (the file stays); any other failure drops the file. `cost_agreed`:
    /// the person allowed the memory the file asks for (only needed above 256 MiB).
    pub(super) fn import_passphrase(self: &Arc<Self>, passphrase: Passphrase, cost_agreed: bool) {
        let Some((name, bytes)) = lock(&self.pending_age).clone() else {
            return;
        };
        let (inner, lang) = (self.clone(), self.lang_env.clone());
        self.spawn(async move {
            let opened = inner
                .rt
                .spawn_blocking(move || {
                    let r = backup::parse_bytes_with(
                        &bytes,
                        Some(&passphrase),
                        cost_agreed,
                        lang.as_deref(),
                    );
                    (r, bytes)
                })
                .await
                .unwrap_or((Err(backup::Error::Resources), Vec::new()));
            match opened {
                (Ok((parsed, info)), _) => {
                    *lock(&inner.pending_age) = None;
                    inner.show_preview(&name, parsed, info);
                }
                (Err(backup::Error::WrongPassphrase), bytes) => {
                    inner.passphrase_view(&name, &bytes, Some(backup::Error::WrongPassphrase));
                }
                (Err(e), _) => {
                    *lock(&inner.pending_age) = None;
                    inner.backup_view("failed", Some(e), &name, None);
                }
            }
        });
    }
}
