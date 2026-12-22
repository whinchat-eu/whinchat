//! Synthetic data for load tests and `--demo` at scale: deterministic (one seed, no clock,
//! no entropy), invented words only, example names. Nothing here looks like real content.
//!
//! Used by the load test of the cache (`core/cache/perf.rs`, run by `tools/perf-cache.sh`)
//! and by the demo's scale mode (`core/demo/scale.rs`, `WHINCHAT_DEMO_SCALE`).

use whinchat_protocol::{
    AccountId, Conversation, ConversationId, ConversationKind, Message, MessageId, Sender,
};

/// A small, fast, deterministic generator (xorshift64*). Not for anything secret.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        // A zero state would stay zero.
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number below `n` (`n > 0`).
    pub fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next_u64() % (n.max(1) as u64)).unwrap_or(0)
    }

    /// A number in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

const SYLLABLES: [&str; 24] = [
    "ba", "ko", "ri", "tu", "me", "sa", "no", "li", "ve", "do", "pa", "ze", "mi", "ra", "fo", "gu",
    "he", "ni", "so", "ta", "wu", "ke", "la", "py",
];

/// The word list: the same on every run. The first words are the common ones.
pub fn vocabulary(size: usize) -> Vec<String> {
    let mut rng = Rng::new(7);
    let mut words = Vec::with_capacity(size);
    let mut seen = std::collections::HashSet::new();
    while words.len() < size {
        let syllables = 1 + rng.below(3) + usize::from(words.len() > size / 4);
        let w: String = (0..syllables)
            .map(|_| SYLLABLES[rng.below(SYLLABLES.len())])
            .collect();
        if seen.insert(w.clone()) {
            words.push(w);
        }
    }
    words
}

/// How much to make.
#[derive(Clone, Debug)]
pub struct Spec {
    pub accounts: usize,
    /// In all accounts together.
    pub conversations: usize,
    /// In all conversations together.
    pub messages: usize,
    pub seed: u64,
    /// Words in the vocabulary.
    pub words: usize,
    /// The newest message is sent at this time (ms since the epoch).
    pub newest_ms: i64,
    /// The messages span this many days back from `newest_ms`.
    pub days: u32,
}

impl Spec {
    /// The size of the Etappe 7c load test: 10 accounts, 2,000 conversations, 500,000 messages.
    pub fn load_test() -> Self {
        Self {
            accounts: 10,
            conversations: 2_000,
            messages: 500_000,
            seed: 20_261_222,
            words: 4_000,
            newest_ms: 1_800_000_000_000,
            days: 700,
        }
    }
}

/// The key of the n-th synthetic account.
#[cfg(test)]
pub fn account_key(n: usize) -> String {
    format!("synth:acct{n}")
}

/// A synthetic world: counts per conversation are fixed at construction.
pub struct World {
    pub spec: Spec,
    vocab: Vec<String>,
    /// Messages of each conversation, by global conversation number.
    counts: Vec<usize>,
}

impl World {
    pub fn new(spec: Spec) -> Self {
        let vocab = vocabulary(spec.words);
        let n = spec.conversations.max(1);
        let mut rng = Rng::new(spec.seed);
        // A heavy tail: a few busy conversations, many quiet ones; the first one is the
        // "long conversation" of the scroll test.
        let weights: Vec<f64> = (0..n)
            .map(|i| {
                if i == 0 {
                    0.0
                } else {
                    1.0 / (0.05 + rng.unit()).powf(1.3)
                }
            })
            .collect();
        let long = (spec.messages / 25).min(spec.messages);
        let rest = spec.messages - long;
        let total: f64 = weights.iter().sum();
        let mut counts: Vec<usize> = weights
            .iter()
            .map(|w| (w / total * rest as f64) as usize)
            .collect();
        counts[0] = long;
        // Rounding: give the remainder to the last conversation.
        let made: usize = counts.iter().sum();
        if let Some(last) = counts.last_mut() {
            *last += spec.messages.saturating_sub(made);
        }
        Self {
            spec,
            vocab,
            counts,
        }
    }

    #[cfg(test)]
    pub fn conversation_count(&self) -> usize {
        self.counts.len()
    }

    /// The account a global conversation number belongs to.
    #[cfg(test)]
    pub fn account_of(&self, conv: usize) -> usize {
        conv % self.spec.accounts.max(1)
    }

    pub fn messages_in(&self, conv: usize) -> usize {
        self.counts.get(conv).copied().unwrap_or(0)
    }

    pub fn conversation_id(conv: usize) -> String {
        format!("room{conv}")
    }

    /// The global conversation numbers of one account.
    pub fn conversations_of(&self, account: usize) -> impl Iterator<Item = usize> + use<'_> {
        let step = self.spec.accounts.max(1);
        (account..self.counts.len()).step_by(step)
    }

    fn word(&self, rng: &mut Rng) -> &str {
        // Roughly Zipf: the cube of a uniform number favours the first words.
        let u = rng.unit();
        let i = (u * u * u * self.vocab.len() as f64) as usize;
        &self.vocab[i.min(self.vocab.len() - 1)]
    }

    pub fn text(&self, rng: &mut Rng) -> String {
        let n = 3 + rng.below(28);
        let mut s = String::new();
        for i in 0..n {
            if i > 0 {
                s.push(' ');
            }
            s.push_str(self.word(rng));
        }
        // Now and then a fixed word that the search test looks for.
        match rng.below(50) {
            0 => s.push_str(" gammaray"),
            1 => s.push_str(" Süd école"),
            _ => {}
        }
        s
    }

    /// The conversation list entry of a global conversation number.
    pub fn conversation(&self, conv: usize) -> Conversation {
        let kind = match conv % 7 {
            0 => ConversationKind::Channel,
            1 | 2 => ConversationKind::Group,
            _ => ConversationKind::Direct,
        };
        let newest = self.spec.newest_ms - i64::try_from(conv).unwrap_or(0) * 60_000;
        Conversation {
            id: ConversationId(Self::conversation_id(conv)),
            title: format!("Synthetic room {conv}"),
            kind,
            last_activity_ms: Some(newest),
            preview: Some("synthetic preview".to_string()),
            muted: conv.is_multiple_of(11),
            unread: u32::try_from(conv % 4).unwrap_or(0),
        }
    }

    /// The messages `from..to` (oldest first) of a conversation: the same on every call.
    pub fn messages(&self, conv: usize, from: usize, to: usize) -> Vec<Message> {
        let count = self.messages_in(conv);
        let to = to.min(count);
        let span_ms = i64::from(self.spec.days) * 86_400_000;
        let id = Self::conversation_id(conv);
        let people = 2 + conv % 6;
        (from..to)
            .map(|j| {
                // Each message has its own generator: independent of the order of the calls.
                let mut rng = Rng::new(
                    self.spec.seed ^ ((conv as u64) << 32) ^ (j as u64).wrapping_mul(0x1000_0001),
                );
                // Spread over the span, oldest first; a small jitter keeps the times distinct.
                let back = span_ms * i64::try_from(count - j).unwrap_or(0)
                    / i64::try_from(count + 1).unwrap_or(1);
                let who = rng.below(people);
                let own = who == 0;
                Message {
                    id: MessageId(format!("{id}-m{j}")),
                    conversation: ConversationId(id.clone()),
                    sender: Sender {
                        id: Some(AccountId(format!("user{who}"))),
                        name: if own {
                            "Synthetic Me".to_string()
                        } else {
                            format!("Synthetic Person {who}")
                        },
                    },
                    text: self.text(&mut rng),
                    sent_at_ms: Some(
                        self.spec.newest_ms - back + i64::try_from(rng.below(1000)).unwrap_or(0),
                    ),
                    from_me: own,
                    mentions_me: !own && rng.below(200) == 0,
                    ..Message::default()
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> World {
        World::new(Spec {
            accounts: 3,
            conversations: 20,
            messages: 2_000,
            words: 300,
            days: 30,
            ..Spec::load_test()
        })
    }

    #[test]
    fn the_same_seed_gives_the_same_world() {
        let (a, b) = (small(), small());
        assert_eq!(a.counts, b.counts);
        assert_eq!(a.messages(3, 0, 20), b.messages(3, 0, 20));
        // Any part of a conversation is the same however it is asked for.
        let whole = a.messages(0, 0, 60);
        assert_eq!(a.messages(0, 10, 30), whole[10..30]);
    }

    #[test]
    fn the_totals_are_met_and_every_conversation_has_a_place() {
        let w = small();
        let total: usize = (0..w.conversation_count()).map(|c| w.messages_in(c)).sum();
        assert_eq!(total, 2_000);
        let listed: usize = (0..3).map(|a| w.conversations_of(a).count()).sum();
        assert_eq!(listed, 20);
        assert!(w.messages_in(0) >= 2_000 / 25);
    }

    #[test]
    fn messages_are_ordered_in_time_and_have_unique_ids() {
        let w = small();
        let list = w.messages(0, 0, w.messages_in(0));
        assert!(list.windows(2).all(|p| p[0].sent_at_ms <= p[1].sent_at_ms));
        let ids: std::collections::HashSet<_> = list.iter().map(|m| &m.id).collect();
        assert_eq!(ids.len(), list.len());
        assert!(list.iter().all(|m| m.text.split(' ').count() >= 3));
    }
}
