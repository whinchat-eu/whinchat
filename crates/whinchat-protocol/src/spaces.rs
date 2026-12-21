//! Spaces (Matrix): groups of rooms, and the browser (single sign-on)
//! sign-in a homeserver may offer.
//!
//! Both are additive: a backend offers them through `Capabilities::spaces`
//! and `Capabilities::sso_sign_in`; the interface hides what is not offered.

/// Which kind of room a space lists.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpaceChildKind {
    /// A room to talk in.
    Room,
    /// Another space (nesting).
    Space,
}

/// A space the account is in or is invited to.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Space {
    /// The room id of the space.
    pub id: crate::ConversationId,
    pub name: String,
    /// The spaces this one is a child of (`m.space.parent` and the `m.space.child`
    /// events of the parents the account knows).
    pub parents: Vec<crate::ConversationId>,
    /// The rooms and spaces the space lists (`m.space.child`), joined or not.
    pub children: Vec<crate::ConversationId>,
    /// The account is invited and has not joined yet.
    pub invited: bool,
}

/// A room or space of a space's hierarchy, as the homeserver lists it.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SpaceRoom {
    pub id: crate::ConversationId,
    pub name: String,
    pub topic: Option<String>,
    pub kind: SpaceChildKind,
    pub joined_members: u64,
    /// The account has joined it.
    pub joined: bool,
    /// The space's owner suggests it to new members.
    pub suggested: bool,
    /// Servers a join may go through (`via`).
    pub via: Vec<String>,
}

/// A single sign-on provider the homeserver names.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct IdentityProvider {
    pub id: String,
    pub name: String,
}

/// What a homeserver offers to sign in with, before anybody signed in.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct SsoOptions {
    pub password: bool,
    /// Single sign-on in the browser is offered.
    pub sso: bool,
    /// The providers to choose from; empty with `sso`: the server decides.
    pub providers: Vec<IdentityProvider>,
}
