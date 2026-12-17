//! How long the cache keeps messages, per account.

/// The retention setting of one account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retention {
    /// Nothing is stored; what exists is wiped at once.
    Off,
    Days7,
    Days30,
    Year,
    Forever,
}

const DAY_MS: i64 = 86_400_000;

impl Retention {
    /// The default for an account that has no choice yet.
    pub const DEFAULT: Self = Self::Days30;

    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::Days7,
        Self::Days30,
        Self::Year,
        Self::Forever,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::Year => "1y",
            Self::Forever => "forever",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.name() == name)
    }

    /// Messages older than this time (ms since the epoch) are not kept; `None`
    /// keeps all. `Off` keeps nothing: its cutoff is the future.
    pub fn cutoff(self, now_ms: i64) -> Option<i64> {
        match self {
            Self::Off => Some(i64::MAX),
            Self::Days7 => Some(now_ms.saturating_sub(7 * DAY_MS)),
            Self::Days30 => Some(now_ms.saturating_sub(30 * DAY_MS)),
            Self::Year => Some(now_ms.saturating_sub(365 * DAY_MS)),
            Self::Forever => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_the_default_is_30_days() {
        for r in Retention::ALL {
            assert_eq!(Retention::from_name(r.name()), Some(r));
        }
        assert_eq!(Retention::from_name("2d"), None);
        assert_eq!(Retention::DEFAULT, Retention::Days30);
    }

    #[test]
    fn cutoffs() {
        let now = 1_000 * DAY_MS;
        assert_eq!(Retention::Days7.cutoff(now), Some(993 * DAY_MS));
        assert_eq!(Retention::Year.cutoff(now), Some(635 * DAY_MS));
        assert_eq!(Retention::Forever.cutoff(now), None);
        assert_eq!(Retention::Off.cutoff(now), Some(i64::MAX));
    }
}
