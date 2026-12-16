//! Device verification by emoji comparison (SAS), for backends with
//! end-to-end encryption that lets people check each other's keys.
//!
//! The flow, from the person's side: one side starts a verification
//! (`start_verification`), the other accepts it (`accept_verification`), both
//! see the same short list of emoji (`verification_emojis`) and say whether
//! they match (`confirm_verification`). Everything that happens on the
//! service's side arrives as [`Event::Verification`](crate::Event) with the
//! new [`VerificationState`]; the methods only act.

use crate::model::AccountId;

/// Names one running verification, unique within one backend instance.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct VerificationId(pub String);

/// One emoji of the comparison, with its name for people who cannot see it.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct VerificationEmoji {
    pub symbol: String,
    /// A short English name, for example `Dog`.
    pub description: String,
}

/// Where a verification stands.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum VerificationState {
    /// The other side asked to verify; `accept_verification` answers.
    Requested,
    /// Both sides agreed to verify; the emoji follow.
    Ready,
    /// The emoji are available through `verification_emojis`.
    EmojisReady(Vec<VerificationEmoji>),
    /// This side confirmed; waiting for the other side.
    Confirmed,
    /// Both sides confirmed: the other side's keys are verified.
    Done,
    /// Ended without success; `reason` is a short text for people.
    Cancelled { reason: String },
}

/// What the other party of a verification is: another person, or another
/// device of the same account.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct VerificationInfo {
    pub id: VerificationId,
    /// The person (or, for a device of the own account, the own account).
    pub with: AccountId,
    pub state: VerificationState,
}
