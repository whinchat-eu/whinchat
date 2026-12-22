//! The demo at scale, for load tests and soak runs: `WHINCHAT_DEMO_SCALE=<accounts>:<conversations
//! per account>:<messages per conversation>` (for example `10:200:50`) makes that many demo
//! accounts with synthetic conversations (`core/synth.rs`) instead of the three small ones.
//! Without the variable nothing here runs. Everything is invented and held in memory; the real
//! profile is never read.

use std::sync::{Arc, OnceLock};

use super::{Conv, DemoBackend, SPECS};
use crate::core::state::now_ms;
use crate::core::store::{AccountMeta, Area, StoreData};
use crate::core::synth::{Spec, World};

/// The prefix of the profile names of scaled accounts.
const PREFIX: &str = "demo-scale-";
/// The most accounts, conversations and messages the variable may ask for (a typo must not eat
/// the memory of the machine).
const MAX_ACCOUNTS: usize = 32;
const MAX_CONVS: usize = 5_000;
const MAX_MESSAGES: usize = 1_000_000;

/// What `WHINCHAT_DEMO_SCALE` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale {
    pub accounts: usize,
    pub convs_per_account: usize,
    pub messages_per_conv: usize,
}

impl Scale {
    /// `10:200:50`; `None` for anything else (the plain demo runs then).
    pub fn parse(text: &str) -> Option<Self> {
        let mut it = text.split(':').map(|p| p.trim().parse::<usize>().ok());
        let (accounts, convs_per_account, messages_per_conv) =
            (it.next()??, it.next()??, it.next()??);
        if it.next().is_some()
            || !(1..=MAX_ACCOUNTS).contains(&accounts)
            // The demo's event stream writes into the first eight conversations.
            || convs_per_account < 8
            || !(1..=MAX_CONVS).contains(&(accounts * convs_per_account))
            || accounts * convs_per_account * messages_per_conv > MAX_MESSAGES
        {
            return None;
        }
        Some(Self {
            accounts,
            convs_per_account,
            messages_per_conv,
        })
    }
}

/// The scale of this run, from the environment (read once).
pub fn from_env() -> Option<Scale> {
    static SCALE: OnceLock<Option<Scale>> = OnceLock::new();
    *SCALE.get_or_init(|| {
        std::env::var("WHINCHAT_DEMO_SCALE")
            .ok()
            .and_then(|v| Scale::parse(&v))
    })
}

fn profile(i: usize) -> String {
    format!("{PREFIX}{i}")
}

fn world(scale: Scale) -> &'static World {
    static WORLD: OnceLock<World> = OnceLock::new();
    WORLD.get_or_init(|| {
        World::new(Spec {
            accounts: scale.accounts,
            conversations: scale.accounts * scale.convs_per_account,
            messages: scale.accounts * scale.convs_per_account * scale.messages_per_conv,
            newest_ms: now_ms(),
            days: 60,
            words: 1_500,
            ..Spec::load_test()
        })
    })
}

/// The accounts and areas of a scaled run.
pub fn seed(scale: Scale) -> StoreData {
    let area = |id: &str, name: &str| Area {
        id: id.into(),
        name: name.into(),
    };
    StoreData {
        areas: vec![area("area-work", "Work"), area("area-private", "Private")],
        accounts: (0..scale.accounts)
            .map(|i| {
                let s = &SPECS[i % SPECS.len()];
                let mut m = AccountMeta::new("demo", &profile(i));
                m.label = format!("Scale {i}");
                m.color = s.color.into();
                m.abbr = format!("S{}", i % 10);
                m.area = Some(s.area.into());
                m.allow_unprotected = s.level == super::DemoLevel::Unprotected;
                m
            })
            .collect(),
    }
}

/// The backend of a scaled profile; `None` for any other profile.
pub fn backend(scale: Scale, name: &str) -> Option<Arc<DemoBackend>> {
    let index: usize = name.strip_prefix(PREFIX)?.parse().ok()?;
    if index >= scale.accounts {
        return None;
    }
    let spec = &SPECS[index % SPECS.len()];
    let backend = DemoBackend::new(spec, name, true);
    let w = world(scale);
    let convs: Vec<Conv> = w
        .conversations_of(index)
        .map(|c| Conv {
            info: w.conversation(c),
            messages: w.messages(c, 0, w.messages_in(c)),
            pins: Vec::new(),
        })
        .collect();
    super::lock(&backend.shared.data).convs = convs;
    Some(Arc::new(backend))
}

pub fn profiles(scale: Scale) -> Vec<String> {
    (0..scale.accounts).map(profile).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variable_is_parsed_strictly_and_bounded() {
        assert_eq!(
            Scale::parse("10:200:50"),
            Some(Scale {
                accounts: 10,
                convs_per_account: 200,
                messages_per_conv: 50
            })
        );
        for bad in [
            "",
            "10",
            "10:200",
            "a:b:c",
            "0:10:10",
            "10:200:50:1",
            "10:7:1",
            "33:8:1",
            "10:1000:1000",
            "-1:2:3",
        ] {
            assert_eq!(Scale::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_scaled_backend_holds_its_share_of_the_synthetic_world() {
        let scale = Scale::parse("3:8:10").unwrap();
        let seed = seed(scale);
        assert_eq!(seed.accounts.len(), 3);
        let b = backend(scale, "demo-scale-1").expect("a scaled profile");
        let data = super::super::lock(&b.shared.data);
        assert_eq!(data.convs.len(), 8);
        assert!(data.convs.iter().all(|c| !c.messages.is_empty()));
        drop(data);
        assert!(backend(scale, "demo-scale-3").is_none());
        assert!(backend(scale, "demo-alpha").is_none());
    }
}
