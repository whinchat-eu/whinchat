//! Calendars across accounts, without Qt: a merged read-only agenda, conflict
//! detection between accounts, and the optional mirroring of busy time.
//!
//! - [`agenda`]: the events of all accounts that can read a calendar, merged,
//!   with the account's colour and abbreviation; cached per account in memory
//!   only (never written to disk), with a refresh policy.
//! - [`conflicts`]: overlaps between events of different accounts.
//! - [`edit`]: creating, changing and deleting appointments from the view: the
//!   checks, and the proposal that waits for the person's confirmation.
//! - [`marker`]: the origin marker of a mirrored event: a hash of the source
//!   account and the source event, never the source's details.
//! - [`sync`]: the mirroring. A pure planner over what both calendars hold, and
//!   a runner that applies the plan through [`access::CalendarAccess`].
//! - [`view`]: the JSON the interface shows (agenda, conflicts, the settings of
//!   each pair).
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
//! engine refuses a run unless the pair's switch is on, and the scheduler of the
//! real-time mirroring is only started by a real run (never by a demo run or a
//! test). The settings export never carries these switches, and an import
//! cannot switch them on. Writes are capped per run and per day, a kill switch stops
//! everything, and a dry run reports without writing.

// Some building blocks (reading the day counter, the kill switch) are only used by
// the tests; the hub (`core::hub::calendar`) uses the rest.
#![allow(dead_code)]

pub mod access;
pub mod agenda;
pub mod conflicts;
pub mod edit;
pub mod marker;
pub mod settings;
pub mod sync;
pub mod view;

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
