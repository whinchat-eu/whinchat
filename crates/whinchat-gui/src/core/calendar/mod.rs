//! Calendars across accounts, without Qt: a merged read-only agenda, conflict
//! detection between accounts, and the optional mirroring of busy time.
//!
//! - [`agenda`]: the events of all accounts that can read a calendar, merged,
//!   with the account's colour and abbreviation; cached per account in memory
//!   only (never written to disk), with a refresh policy.
//! - [`conflicts`]: overlaps between events of different accounts.
//! - [`marker`]: the origin marker of a mirrored event: a hash of the source
//!   account and the source event, never the source's details.
//! - [`sync`]: the mirroring. A pure planner over what both calendars hold, and
//!   a runner that applies the plan through [`access::CalendarAccess`].
//!
//! # Mirroring and privacy
//!
//! A mirrored block is an event "Busy" in the other account's calendar, with
//! the start, the end and the all-day flag of the source and nothing else: no
//! title, place, organizer, attendees or link. It still creates data on the
//! other service: that service (and everyone who can see that calendar, such as
//! the people the target calendar is shared with) can see when the person is
//! busy. See `docs/calendar.md`.
//!
//! # Nothing runs by itself
//!
//! Every switch is off by default ([`crate::core::store::CalendarPair`]), the
//! engine refuses a run unless the pair's switch is on, and nothing in the
//! application starts a run yet. The settings export never carries these
//! switches. Writes are capped per run and per day, a kill switch stops
//! everything, and a dry run reports without writing.

// The interface (QML) comes after this module; until it calls the engine the
// items are only used by the tests.
#![allow(dead_code)]

pub mod access;
pub mod agenda;
pub mod conflicts;
pub mod marker;
pub mod settings;
pub mod sync;

#[cfg(test)]
mod fake;
#[cfg(test)]
mod tests;
