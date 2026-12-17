//! The calendar mirroring settings, in the account store
//! ([`CalendarPair`], store version 3).
//!
//! Per ordered pair of accounts (source A to target B) two switches, both off:
//! `busy_block` (mirror on request) and `realtime` (keep the blocks in step
//! by itself, which needs `busy_block`). Switching real time on is the
//! person's explicit decision after [`REALTIME_WARNING_KEY`] was shown; the
//! caller passes `warned = true` to say so. The settings export does not carry
//! these switches (a file must not switch on a feature that writes to another
//! service), and an import leaves them off.

use crate::core::store::{AccountMeta, CalendarPair, MAX_CALENDAR_PAIRS, StoreData};

/// The text key of the warning to show before switching real time on
/// (`locales/*/gui.ftl`).
pub const REALTIME_WARNING_KEY: &str = "calendar-sync-warning";
/// The text key of the notice to show before switching mirroring on.
pub const MIRROR_NOTICE_KEY: &str = "calendar-mirror-notice";

/// The warning, in English, for logs and tests; the interface shows the text
/// of [`REALTIME_WARNING_KEY`].
pub const REALTIME_WARNING: &str = "Mirroring creates a \"Busy\" entry in the other account's calendar for every event of this account. The other service, and everyone who can see that calendar, can see when you are busy. Changes and deletions are copied automatically. Only entries this app created are changed or removed.";

/// Why a setting was not changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingError {
    /// The source or the target account is not in the store.
    UnknownAccount,
    /// Mirroring an account onto itself.
    SameAccount,
    /// A placeholder (an imported account that is not signed in) takes no part.
    Placeholder,
    /// Real time was asked for without the warning having been shown.
    NotWarned,
    /// Real time needs the mirroring switched on first.
    NeedsMirroring,
    /// The account holds the most pairs already.
    TooMany,
}

fn find<'a>(store: &'a mut StoreData, id: &str) -> Option<&'a mut AccountMeta> {
    store.accounts.iter_mut().find(|a| a.id == id)
}

fn checked<'a>(
    store: &'a mut StoreData,
    source: &str,
    target: &str,
) -> Result<&'a mut AccountMeta, SettingError> {
    if source == target {
        return Err(SettingError::SameAccount);
    }
    let t = store
        .accounts
        .iter()
        .find(|a| a.id == target)
        .ok_or(SettingError::UnknownAccount)?;
    let target_placeholder = t.placeholder;
    let s = find(store, source).ok_or(SettingError::UnknownAccount)?;
    if s.placeholder || target_placeholder {
        return Err(SettingError::Placeholder);
    }
    Ok(s)
}

fn entry<'a>(a: &'a mut AccountMeta, target: &str) -> Result<&'a mut CalendarPair, SettingError> {
    if let Some(i) = a.calendar_pairs.iter().position(|p| p.target == target) {
        return Ok(&mut a.calendar_pairs[i]);
    }
    if a.calendar_pairs.len() >= MAX_CALENDAR_PAIRS {
        return Err(SettingError::TooMany);
    }
    a.calendar_pairs.push(CalendarPair::new(target));
    let last = a.calendar_pairs.len() - 1;
    Ok(&mut a.calendar_pairs[last])
}

/// Switches the on-request mirroring of `source` to `target` on or off.
/// Switching it off also switches real time off.
pub fn set_busy_block(
    store: &mut StoreData,
    source: &str,
    target: &str,
    on: bool,
) -> Result<(), SettingError> {
    let a = checked(store, source, target)?;
    let p = entry(a, target)?;
    p.busy_block = on;
    if !on {
        p.realtime = false;
    }
    Ok(())
}

/// Switches real-time sync of `source` to `target` on or off. Switching it on
/// needs `warned` (the person saw the warning) and the mirroring being on.
pub fn set_realtime(
    store: &mut StoreData,
    source: &str,
    target: &str,
    on: bool,
    warned: bool,
) -> Result<(), SettingError> {
    let a = checked(store, source, target)?;
    if on {
        if !warned {
            return Err(SettingError::NotWarned);
        }
        let p = entry(a, target)?;
        if !p.busy_block {
            return Err(SettingError::NeedsMirroring);
        }
        p.realtime = true;
    } else if let Some(p) = a.calendar_pairs.iter_mut().find(|p| p.target == target) {
        p.realtime = false;
    }
    Ok(())
}

/// The pair `source` to `target`, when one is set.
pub fn pair<'a>(store: &'a StoreData, source: &str, target: &str) -> Option<&'a CalendarPair> {
    store
        .accounts
        .iter()
        .find(|a| a.id == source)?
        .calendar_pairs
        .iter()
        .find(|p| p.target == target)
}

/// Removes the pairs that name an account that is gone (sign-out, removal).
pub fn forget_account(store: &mut StoreData, id: &str) {
    for a in &mut store.accounts {
        a.calendar_pairs.retain(|p| p.target != id);
    }
    if let Some(a) = find(store, id) {
        a.calendar_pairs.clear();
    }
}

/// Every pair with real time on, as `(source, pair)`.
pub fn realtime_pairs(store: &StoreData) -> Vec<(&str, &CalendarPair)> {
    store
        .accounts
        .iter()
        .flat_map(|a| a.calendar_pairs.iter().map(move |p| (a.id.as_str(), p)))
        .filter(|(_, p)| p.busy_block && p.realtime)
        .collect()
}
