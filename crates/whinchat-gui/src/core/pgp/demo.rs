//! Synthetic keys for `--demo` pictures. Only a demo run (or a test) may fill the list;
//! a real profile is never touched: [`Pgp::allow_demo`] is called by the core only when the
//! program was started without the real key lookup wiring.

use std::sync::atomic::Ordering;
use std::time::Duration;

use whinchat_pgp::keyring::{Keyring, Source, Trust};

use super::Pgp;

const PASS: &str = "demo passphrase only";

impl Pgp {
    pub(crate) fn allow_demo(&self) {
        self.demo.store(true, Ordering::Relaxed);
    }

    /// Fills an empty list with an own key and contacts in every state. A no-op outside
    /// a demo run and when the list already holds a key.
    pub fn seed_demo(&self) {
        if !self.demo.load(Ordering::Relaxed) {
            return;
        }
        let now = self.now();
        let day = Duration::from_hours(24);
        let mut tmp = Keyring::new();
        // (name, address, days valid, days ago created, source, level)
        let people = [
            ("Demo Bob", "bob", 365, 30, Source::File, Trust::Verified),
            ("Demo Carol", "carol", 0, 10, Source::Wkd, Trust::Seen),
            (
                "Demo Dave",
                "dave",
                365,
                5,
                Source::Received,
                Trust::Blocked,
            ),
            (
                "Demo Erin",
                "erin",
                365,
                400,
                Source::Manual,
                Trust::Unknown,
            ),
            (
                "Demo Frank",
                "frank",
                180,
                20,
                Source::Keyserver,
                Trust::Unknown,
            ),
        ];
        let mut made = Vec::new();
        for (name, local, days, ago, source, level) in people {
            let uid = format!("{name} <{local}@example.invalid>");
            let at = now - day * ago;
            if let Ok(fp) = tmp.generate_own(&uid, PASS, days, at)
                && let Ok(public) = tmp.export_public(&fp)
            {
                made.push((public, source, level, fp));
            }
        }
        // A second key for Carol's address: a key change that waits for a decision.
        let change = tmp
            .generate_own("Demo Carol <carol@example.invalid>", PASS, 365, now)
            .and_then(|fp| tmp.export_public(&fp));
        let mut g = self.lock();
        if g.locked
            || !g.file.ring.own_keys(now).is_empty()
            || !g.file.ring.contacts(now).is_empty()
        {
            return;
        }
        if let Ok(own) =
            g.file
                .ring
                .generate_own("Demo Alice <alice@example.invalid>", PASS, 365, now)
        {
            g.file.config.own_key = own;
        }
        g.file.config.enabled = true;
        self.enabled.store(true, Ordering::Relaxed);
        let ring = &mut g.file.ring;
        for (public, source, level, fp) in &made {
            let _ = ring.import_public(public.as_bytes(), *source, now);
            ring.set_trust(fp, *level);
        }
        if let Ok(public) = change {
            let _ = ring.import_public(public.as_bytes(), Source::Wkd, now);
        }
        drop(g);
        self.changed();
    }
}
