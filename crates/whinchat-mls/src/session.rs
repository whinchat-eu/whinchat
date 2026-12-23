//! One end-to-end encrypted one-to-one session: an MLS group with two members.
//!
//! The state machine of `docs/mls.md`. The session never sends anything itself: every action
//! returns the wire text for the caller to send, and `receive` takes what arrived, in the order
//! of the conversation.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use openmls::prelude::tls_codec::Deserialize as _;
use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::wire::{self, Kind};

/// RFC 9420 suite 1. Not post-quantum (see `docs/mls.md`).
pub const SUITE: Ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
/// The most bytes of text in one message.
pub const MAX_PLAINTEXT: usize = 8000;
/// A key renewal is made before this many own messages in one epoch.
pub const RENEW_AFTER: u32 = 50;
/// Messages of the next epoch held back before the session counts as out of step.
pub const MAX_HELD: usize = 3;
const PAST_EPOCHS: usize = 3;
const OUT_OF_ORDER: u32 = 100;
const MAX_FORWARD: u32 = 1000;
const CREDENTIAL: &[u8] = b"whinchat";

/// The MLS identity of an account on this computer (an Ed25519 key pair).
pub struct Identity {
    keys: SignatureKeyPair,
}

impl Identity {
    pub fn generate() -> Option<Self> {
        SignatureKeyPair::new(SUITE.signature_algorithm())
            .ok()
            .map(|keys| Self { keys })
    }

    /// The public key, which the other side pins.
    pub fn public(&self) -> &[u8] {
        self.keys.public()
    }

    pub fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(serde_json::to_vec(&self.keys).unwrap_or_default())
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let keys: SignatureKeyPair = serde_json::from_slice(bytes).ok()?;
        (keys.signature_scheme() == SUITE.signature_algorithm()).then_some(Self { keys })
    }

    fn credential(&self) -> CredentialWithKey {
        CredentialWithKey {
            credential: BasicCredential::new(CREDENTIAL.to_vec()).into(),
            signature_key: self.keys.public().into(),
        }
    }
}

/// Why a session cannot be used until it is rebuilt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Broken {
    /// A key renewal went missing, or the two sides disagree about the epoch.
    OutOfStep,
    /// The state came back from an older copy (a backup); its keys are never used again.
    Restored,
    /// The other side started a new session (its old one was lost).
    PeerRestarted,
    /// The other side ended the session (or someone sent an end in its name): nothing is sent
    /// in plain text until the person ends it here too or rebuilds it.
    EndedByPeer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Idle,
    /// An invitation went out; waiting for the acceptance.
    Inviting,
    /// An invitation came in; waiting for the person's decision.
    Invited,
    Active,
    Broken(Broken),
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Inviting => "inviting",
            Self::Invited => "invited",
            Self::Active => "active",
            Self::Broken(Broken::OutOfStep) => "out-of-step",
            Self::Broken(Broken::Restored) => "restored",
            Self::Broken(Broken::PeerRestarted) => "peer-restarted",
            Self::Broken(Broken::EndedByPeer) => "ended-by-peer",
        }
    }

    /// Plain text must not be sent: a session exists or is being set up by this side.
    pub fn protects(self) -> bool {
        matches!(self, Self::Inviting | Self::Active | Self::Broken(_))
    }
}

/// Why a message cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    /// Changed, cut, not an MLS message of the expected kind, or already read.
    Damaged,
    /// For another session (an older one, or not for this installation).
    OtherSession,
    /// Written by this person on another device or before a restore.
    OtherDevice,
}

/// What one wire message did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Text(String),
    /// An invitation waits for the person's decision.
    Invitation,
    /// The other side accepted: the session is active.
    Started,
    Declined,
    Ended,
    /// The other side renewed the keys.
    Renewed,
    /// A message of the next epoch, held back until its key renewal arrives.
    Waiting,
    /// The session is out of step now; it has to be rebuilt.
    OutOfStep,
    Unreadable(Unreadable),
    /// Nothing to do (an own echo, a stale invitation).
    Ignored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Not possible in this phase.
    State,
    TooLarge,
    /// The library refused (a broken state, a bad key package).
    Failed,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    v: u32,
    phase: Phase,
    group: Option<String>,
    offer: Option<String>,
    own_offer: Option<String>,
    peer_key: Option<String>,
    held: Vec<String>,
    sent: u32,
    store: Vec<(String, String)>,
}

pub struct Session {
    provider: OpenMlsRustCrypto,
    phase: Phase,
    group: Option<MlsGroup>,
    /// The other side's invitation (its key package) while it waits for a decision.
    offer: Option<Vec<u8>>,
    /// The reference of the own key package while an invitation is out.
    own_offer: Option<Vec<u8>>,
    peer_key: Option<Vec<u8>>,
    held: Vec<String>,
    sent: u32,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

fn out(kind: Kind, m: &MlsMessageOut) -> Result<String, Error> {
    m.to_bytes()
        .map(|b| wire::encode(kind, &b))
        .map_err(|_| Error::Failed)
}

fn join_config() -> MlsGroupJoinConfig {
    MlsGroupJoinConfig::builder()
        .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
        .max_past_epochs(PAST_EPOCHS)
        .sender_ratchet_configuration(SenderRatchetConfiguration::new(OUT_OF_ORDER, MAX_FORWARD))
        .use_ratchet_tree_extension(true)
        .build()
}

impl Session {
    pub fn new() -> Self {
        Self {
            provider: OpenMlsRustCrypto::default(),
            phase: Phase::Idle,
            group: None,
            offer: None,
            own_offer: None,
            peer_key: None,
            held: Vec::new(),
            sent: 0,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Both sides invited at once and this side's invitation lost: the other's waits for the
    /// person, and the own one still stands (its reference is kept).
    pub fn crossed(&self) -> bool {
        self.phase == Phase::Invited && self.own_offer.is_some()
    }

    /// Plain text must not be sent: [`Phase::protects`], or this side answers crossed
    /// invitations (it pressed "start" itself).
    pub fn protects(&self) -> bool {
        self.phase.protects() || self.crossed()
    }

    /// An invitation waits for a decision (also one that would replace a broken session).
    pub fn has_offer(&self) -> bool {
        self.offer.is_some()
    }

    /// The other side's identity key: of the active session, or of the waiting invitation.
    pub fn peer_key(&self) -> Option<Vec<u8>> {
        if let Some(o) = &self.offer {
            return Self::key_package(&self.provider, o)
                .map(|kp| kp.leaf_node().signature_key().as_slice().to_vec());
        }
        self.peer_key.clone()
    }

    pub fn epoch(&self) -> Option<u64> {
        self.group.as_ref().map(|g| g.epoch().as_u64())
    }

    /// Forgets all group secrets and key packages.
    fn wipe(&mut self) {
        self.provider = OpenMlsRustCrypto::default();
        self.group = None;
        self.own_offer = None;
        self.held.clear();
        self.sent = 0;
    }

    fn key_package(provider: &OpenMlsRustCrypto, bytes: &[u8]) -> Option<KeyPackage> {
        let MlsMessageBodyIn::KeyPackage(kp) =
            MlsMessageIn::tls_deserialize_exact(bytes).ok()?.extract()
        else {
            return None;
        };
        let kp = kp
            .validate(provider.crypto(), ProtocolVersion::Mls10)
            .ok()?;
        (kp.ciphersuite() == SUITE).then_some(kp)
    }

    /// Starts (or rebuilds) a session: the invitation to send.
    pub fn invite(&mut self, id: &Identity) -> Result<String, Error> {
        if self.phase == Phase::Active {
            return Err(Error::State);
        }
        self.wipe();
        let bundle = KeyPackage::builder()
            .build(SUITE, &self.provider, &id.keys, id.credential())
            .map_err(|_| Error::Failed)?;
        let kp = bundle.key_package().clone();
        let r = kp
            .hash_ref(self.provider.crypto())
            .map_err(|_| Error::Failed)?;
        let text = out(Kind::Invite, &MlsMessageOut::from(kp))?;
        self.own_offer = Some(r.as_slice().to_vec());
        self.offer = None;
        self.phase = Phase::Inviting;
        Ok(text)
    }

    /// Accepts the waiting invitation: the acceptance to send. The session is active.
    pub fn accept(&mut self, id: &Identity) -> Result<String, Error> {
        let Some(offer) = self.offer.clone() else {
            return Err(Error::State);
        };
        self.wipe();
        let kp = Self::key_package(&self.provider, &offer).ok_or(Error::Failed)?;
        let mut group = MlsGroup::builder()
            .ciphersuite(SUITE)
            .with_wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
            .max_past_epochs(PAST_EPOCHS)
            .sender_ratchet_configuration(SenderRatchetConfiguration::new(
                OUT_OF_ORDER,
                MAX_FORWARD,
            ))
            .use_ratchet_tree_extension(true)
            .build(&self.provider, &id.keys, id.credential())
            .map_err(|_| Error::Failed)?;
        let (_, welcome, _) = group
            .add_members(&self.provider, &id.keys, std::slice::from_ref(&kp))
            .map_err(|_| Error::Failed)?;
        group
            .merge_pending_commit(&self.provider)
            .map_err(|_| Error::Failed)?;
        let text = out(Kind::Accept, &welcome)?;
        self.peer_key = Some(kp.leaf_node().signature_key().as_slice().to_vec());
        self.group = Some(group);
        self.offer = None;
        self.phase = Phase::Active;
        Ok(text)
    }

    /// Declines the waiting invitation: the answer to send.
    pub fn decline(&mut self) -> Result<String, Error> {
        if self.offer.take().is_none() {
            return Err(Error::State);
        }
        if self.phase == Phase::Invited {
            // Crossed: the own invitation (and its key package) still stands.
            self.phase = if self.own_offer.is_some() {
                Phase::Inviting
            } else {
                Phase::Idle
            };
        }
        Ok(wire::encode(Kind::Decline, b""))
    }

    /// Ends the session (any phase): the notice to send. Plain text is allowed again.
    pub fn end(&mut self) -> String {
        self.wipe();
        self.offer = None;
        self.phase = Phase::Idle;
        wire::encode(Kind::End, b"")
    }

    /// The state came back from an older copy: no secret of it is used again.
    pub fn mark_restored(&mut self) {
        let protected = self.protects();
        self.wipe();
        if protected {
            self.phase = Phase::Broken(Broken::Restored);
        }
    }

    fn our_turn(&self) -> bool {
        self.group
            .as_ref()
            .is_some_and(|g| u64::from(g.own_leaf_index().u32()) == g.epoch().as_u64() % 2)
    }

    /// A key renewal should go out before the next message.
    pub fn renewal_due(&self) -> bool {
        self.phase == Phase::Active
            && self.sent >= RENEW_AFTER
            && self.our_turn()
            && self
                .group
                .as_ref()
                .is_some_and(|g| g.pending_commit().is_none())
    }

    /// The key renewal (a commit) to send; it counts once `confirm_renewal` is called after the
    /// send went through. `Err(State)` when it is not this side's turn.
    pub fn begin_renewal(&mut self, id: &Identity) -> Result<String, Error> {
        if self.phase != Phase::Active || !self.our_turn() {
            return Err(Error::State);
        }
        let group = self.group.as_mut().ok_or(Error::State)?;
        let bundle = group
            .self_update(&self.provider, &id.keys, LeafNodeParameters::default())
            .map_err(|_| Error::Failed)?;
        out(Kind::Msg, bundle.commit())
    }

    /// The renewal was sent: its keys are used from now on.
    pub fn confirm_renewal(&mut self) -> Result<(), Error> {
        let group = self.group.as_mut().ok_or(Error::State)?;
        group
            .merge_pending_commit(&self.provider)
            .map_err(|_| Error::Failed)?;
        self.sent = 0;
        Ok(())
    }

    /// The renewal could not be sent: forget it.
    pub fn cancel_renewal(&mut self) {
        if let Some(g) = self.group.as_mut() {
            let _ = g.clear_pending_commit(self.provider.storage());
        }
    }

    /// Test only: a renewal made out of turn, as a damaged client would.
    #[cfg(any(test, feature = "testing"))]
    pub fn renewal_out_of_turn(&mut self, id: &Identity) -> Result<String, Error> {
        let group = self.group.as_mut().ok_or(Error::State)?;
        let bundle = group
            .self_update(&self.provider, &id.keys, LeafNodeParameters::default())
            .map_err(|_| Error::Failed)?;
        out(Kind::Msg, bundle.commit())
    }

    /// Test only: a renewal that brings a new identity key, as a client handing the session
    /// to another key would.
    #[cfg(any(test, feature = "testing"))]
    pub fn renewal_with_new_key(&mut self, id: &Identity, new: &Identity) -> Result<String, Error> {
        let group = self.group.as_mut().ok_or(Error::State)?;
        let signer = NewSignerBundle {
            signer: &new.keys,
            credential_with_key: new.credential(),
        };
        let bundle = group
            .self_update_with_new_signer(
                &self.provider,
                &id.keys,
                signer,
                LeafNodeParameters::default(),
            )
            .map_err(|_| Error::Failed)?;
        out(Kind::Msg, bundle.commit())
    }

    /// The wire text of a text message.
    pub fn encrypt(&mut self, id: &Identity, text: &str) -> Result<String, Error> {
        if self.phase != Phase::Active {
            return Err(Error::State);
        }
        if text.len() > MAX_PLAINTEXT {
            return Err(Error::TooLarge);
        }
        let group = self.group.as_mut().ok_or(Error::State)?;
        let m = group
            .create_message(&self.provider, &id.keys, text.as_bytes())
            .map_err(|_| Error::Failed)?;
        self.sent += 1;
        out(Kind::Msg, &m)
    }

    /// Takes one message of the conversation (in its order). Returns what it did, and for a key
    /// renewal also what the messages held back for it did (each with its wire text).
    pub fn receive(&mut self, text: &str, from_me: bool) -> Vec<(String, Event)> {
        let Some(w) = wire::parse(text) else {
            return vec![(text.to_string(), Event::Unreadable(Unreadable::Damaged))];
        };
        if from_me {
            // This installation cannot read its own messages; the caller remembers them.
            return vec![(text.to_string(), Event::Ignored)];
        }
        let event = match w.kind {
            Kind::Invite => self.on_invite(&w.payload),
            Kind::Accept => self.on_accept(&w.payload),
            Kind::Msg => return self.on_msg(text, &w.payload),
            Kind::Decline => {
                if self.phase == Phase::Inviting {
                    self.wipe();
                    self.phase = Phase::Idle;
                    Event::Declined
                } else {
                    Event::Ignored
                }
            }
            Kind::End => {
                if self.phase == Phase::Idle && self.offer.is_none() {
                    Event::Ignored
                } else {
                    // An end is not signed: whoever carries the messages can send one. A session
                    // it ends stays closed, so only the person here opens plain text again.
                    let closed =
                        matches!(self.phase, Phase::Active | Phase::Broken(_)) || self.crossed();
                    self.wipe();
                    self.offer = None;
                    self.phase = if closed {
                        Phase::Broken(Broken::EndedByPeer)
                    } else {
                        Phase::Idle
                    };
                    Event::Ended
                }
            }
        };
        vec![(text.to_string(), event)]
    }

    /// The other side ended the session, but plain text is not allowed (policy).
    pub fn keep_closed(&mut self) {
        if self.phase == Phase::Idle {
            self.phase = Phase::Broken(Broken::EndedByPeer);
        }
    }

    fn on_invite(&mut self, payload: &[u8]) -> Event {
        let Some(kp) = Self::key_package(&self.provider, payload) else {
            return Event::Unreadable(Unreadable::Damaged);
        };
        match self.phase {
            Phase::Inviting => {
                // Both invited at the same time: the smaller key package reference wins, so both
                // sides pick the same invitation.
                let theirs = kp.hash_ref(self.provider.crypto()).ok();
                let ours = self.own_offer.clone();
                match (theirs, ours) {
                    (Some(t), Some(o)) if t.as_slice() < o.as_slice() => {
                        // The own invitation is kept (not wiped): this side still holds the chat
                        // and goes back to it when the person declines the other's.
                        self.offer = Some(payload.to_vec());
                        self.phase = Phase::Invited;
                        Event::Invitation
                    }
                    _ => Event::Ignored,
                }
            }
            Phase::Active => {
                // The other side lost its session: nothing goes out until the person decides.
                self.wipe();
                self.offer = Some(payload.to_vec());
                self.phase = Phase::Broken(Broken::PeerRestarted);
                Event::Invitation
            }
            Phase::Broken(_) => {
                self.offer = Some(payload.to_vec());
                Event::Invitation
            }
            Phase::Idle | Phase::Invited => {
                self.offer = Some(payload.to_vec());
                self.phase = Phase::Invited;
                Event::Invitation
            }
        }
    }

    fn on_accept(&mut self, payload: &[u8]) -> Event {
        if self.phase != Phase::Inviting {
            return Event::Ignored;
        }
        let Ok(MlsMessageBodyIn::Welcome(welcome)) =
            MlsMessageIn::tls_deserialize_exact(payload).map(MlsMessageIn::extract)
        else {
            return Event::Unreadable(Unreadable::Damaged);
        };
        let Ok(group) =
            StagedWelcome::new_from_welcome(&self.provider, &join_config(), welcome, None)
                .and_then(|s| s.into_group(&self.provider))
        else {
            return Event::Unreadable(Unreadable::OtherSession);
        };
        let own = group.own_leaf_index();
        let members: Vec<Member> = group.members().collect();
        let peer = members.iter().find(|m| m.index != own);
        if members.len() != 2 || group.ciphersuite() != SUITE || peer.is_none() {
            return Event::Unreadable(Unreadable::Damaged);
        }
        self.peer_key = peer.map(|m| m.signature_key.clone());
        self.group = Some(group);
        self.own_offer = None;
        self.sent = 0;
        self.phase = Phase::Active;
        Event::Started
    }

    fn on_msg(&mut self, text: &str, payload: &[u8]) -> Vec<(String, Event)> {
        let one = |e| vec![(text.to_string(), e)];
        let Some(group) = self.group.as_mut().filter(|_| self.phase == Phase::Active) else {
            return one(Event::Unreadable(Unreadable::OtherSession));
        };
        let Ok(MlsMessageBodyIn::PrivateMessage(pm)) =
            MlsMessageIn::tls_deserialize_exact(payload).map(MlsMessageIn::extract)
        else {
            return one(Event::Unreadable(Unreadable::Damaged));
        };
        if pm.group_id() != group.group_id() {
            return one(Event::Unreadable(Unreadable::OtherSession));
        }
        let (epoch, current) = (pm.epoch().as_u64(), group.epoch().as_u64());
        if epoch > current + 1 {
            self.phase = Phase::Broken(Broken::OutOfStep);
            return one(Event::OutOfStep);
        }
        if epoch == current + 1 {
            if !self.held.iter().any(|h| h == text) {
                self.held.push(text.to_string());
            }
            if self.held.len() >= MAX_HELD {
                self.phase = Phase::Broken(Broken::OutOfStep);
                return one(Event::OutOfStep);
            }
            return one(Event::Waiting);
        }
        let own = group.own_leaf_index();
        let processed = match group.process_message(&self.provider, ProtocolMessage::from(pm)) {
            Ok(p) => p,
            // A commit of an epoch that is already over: the other side went another way (two
            // commits in one epoch). Old text messages are still read (above).
            Err(ProcessMessageError::ValidationError(ValidationError::WrongEpoch))
                if epoch < current =>
            {
                self.phase = Phase::Broken(Broken::OutOfStep);
                return one(Event::OutOfStep);
            }
            Err(_) => return one(Event::Unreadable(Unreadable::Damaged)),
        };
        let from = match processed.sender() {
            Sender::Member(i) if *i != own => *i,
            Sender::Member(_) => return one(Event::Unreadable(Unreadable::OtherDevice)),
            _ => return one(Event::Unreadable(Unreadable::Damaged)),
        };
        match processed.into_content() {
            ProcessedMessageContent::ApplicationMessage(a) => {
                let bytes = a.into_bytes();
                match String::from_utf8(bytes) {
                    Ok(s) if s.len() <= MAX_PLAINTEXT => one(Event::Text(s)),
                    _ => one(Event::Unreadable(Unreadable::Damaged)),
                }
            }
            ProcessedMessageContent::StagedCommitMessage(staged) => {
                let turn = u64::from(from.u32()) == current % 2;
                let membership_kept = staged.add_proposals().next().is_none()
                    && staged.remove_proposals().next().is_none();
                // The pinned and verified key stays the one that signs: no new key in a renewal.
                let same_key = staged
                    .update_path_leaf_node()
                    .is_none_or(|l| Some(l.signature_key().as_slice()) == self.peer_key.as_deref());
                if !turn || !membership_kept || !same_key {
                    self.phase = Phase::Broken(Broken::OutOfStep);
                    return one(Event::OutOfStep);
                }
                if group.merge_staged_commit(&self.provider, *staged).is_err() {
                    self.phase = Phase::Broken(Broken::OutOfStep);
                    return one(Event::OutOfStep);
                }
                self.sent = 0;
                let mut all = one(Event::Renewed);
                for h in std::mem::take(&mut self.held) {
                    if let Some(w) = wire::parse(&h) {
                        all.extend(self.on_msg(&h, &w.payload));
                    }
                }
                all
            }
            ProcessedMessageContent::OwnPrivateMessage => {
                one(Event::Unreadable(Unreadable::OtherDevice))
            }
            _ => one(Event::Unreadable(Unreadable::Damaged)),
        }
    }

    /// The safety number: the same on both sides, 12 groups of 5 digits.
    pub fn safety_number(&self, id: &Identity) -> Option<String> {
        safety_number(id.public(), &self.peer_key()?)
    }

    /// The state for the sealed store (secrets inside).
    pub fn save(&self) -> Zeroizing<Vec<u8>> {
        let store = self
            .provider
            .storage()
            .values
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(k, v)| (B64.encode(k), B64.encode(v)))
            .collect();
        let saved = Saved {
            v: 1,
            phase: self.phase,
            group: self
                .group
                .as_ref()
                .map(|g| B64.encode(g.group_id().as_slice())),
            offer: self.offer.as_ref().map(|o| B64.encode(o)),
            own_offer: self.own_offer.as_ref().map(|o| B64.encode(o)),
            peer_key: self.peer_key.as_ref().map(|o| B64.encode(o)),
            held: self.held.clone(),
            sent: self.sent,
            store,
        };
        Zeroizing::new(serde_json::to_vec(&saved).unwrap_or_default())
    }

    /// A session from `save`; `None` when the bytes are not one.
    pub fn load(bytes: &[u8]) -> Option<Self> {
        let saved: Saved = serde_json::from_slice(bytes).ok()?;
        if saved.v != 1 {
            return None;
        }
        let dec = |s: &String| B64.decode(s).ok();
        let provider = OpenMlsRustCrypto::default();
        {
            let mut values = provider.storage().values.write().ok()?;
            for (k, v) in &saved.store {
                values.insert(dec(k)?, dec(v)?);
            }
        }
        // A group that does not load leaves the session broken below, never idle (plain text).
        let group = saved.group.as_ref().and_then(|g| {
            MlsGroup::load(provider.storage(), &GroupId::from_slice(&dec(g)?))
                .ok()
                .flatten()
        });
        let lost = saved.phase == Phase::Active && group.is_none();
        let mut s = Self {
            provider,
            phase: saved.phase,
            group,
            offer: saved.offer.as_ref().and_then(dec),
            own_offer: saved.own_offer.as_ref().and_then(dec),
            peer_key: saved.peer_key.as_ref().and_then(dec),
            held: saved.held,
            sent: saved.sent,
        };
        if lost {
            s.mark_restored();
        }
        Some(s)
    }
}

/// SHA-256 over both identity keys, sorted, as 60 digits in groups of 5.
pub fn safety_number(a: &[u8], b: &[u8]) -> Option<String> {
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let mut h = Sha256::new();
    h.update(b"whinchat-mls-safety-number-v1");
    for k in [lo, hi] {
        h.update((k.len() as u32).to_be_bytes());
        h.update(k);
    }
    let d = h.finalize();
    let groups: Vec<String> = d[..30]
        .chunks(5)
        .flat_map(|c| {
            let n = c.iter().fold(0u64, |acc, x| (acc << 8) | u64::from(*x));
            // Two groups of 5 digits from 40 bits.
            [n % 100_000, (n / 100_000) % 100_000]
        })
        .map(|n| format!("{n:05}"))
        .collect();
    Some(groups.join(" "))
}
