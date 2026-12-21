//! How long the cache keeps messages, per account (the "self-destruct period" of the settings).

/// The retention setting of one account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retention {
    /// Nothing is stored; what exists is wiped at once.
    Off,
    Hour1,
    Day1,
    Days7,
    Days30,
    Days90,
    Year,
    Forever,
}

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;

impl Retention {
    /// The default for an account that has no choice yet.
    pub const DEFAULT: Self = Self::Days30;

    pub const ALL: [Self; 8] = [
        Self::Off,
        Self::Hour1,
        Self::Day1,
        Self::Days7,
        Self::Days30,
        Self::Days90,
        Self::Year,
        Self::Forever,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Hour1 => "1h",
            Self::Day1 => "1d",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::Days90 => "90d",
            Self::Year => "1y",
            Self::Forever => "forever",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.name() == name)
    }

    /// The days this setting keeps; `None` for forever.
    fn days(self) -> Option<u32> {
        match self {
            Self::Off => Some(0),
            // Rounded up to whole days: a limit of 0 days leaves only `Off`.
            Self::Hour1 | Self::Day1 => Some(1),
            Self::Days7 => Some(7),
            Self::Days30 => Some(30),
            Self::Days90 => Some(90),
            Self::Year => Some(365),
            Self::Forever => None,
        }
    }

    /// The longest setting that keeps at most `max_days` (an organisation's
    /// limit); `self` when it already does. At 0 days the cache is off.
    pub fn clamped(self, max_days: Option<u32>) -> Self {
        let Some(max) = max_days else { return self };
        if self.days().is_some_and(|d| d <= max) {
            return self;
        }
        Self::ALL
            .into_iter()
            .rev()
            .find(|r| r.days().is_some_and(|d| d <= max))
            .unwrap_or(Self::Off)
    }

    /// Messages older than this time (ms since the epoch) are not kept; `None`
    /// keeps all. `Off` keeps nothing: its cutoff is the future.
    pub fn cutoff(self, now_ms: i64) -> Option<i64> {
        match self {
            Self::Off => Some(i64::MAX),
            Self::Hour1 => Some(now_ms.saturating_sub(HOUR_MS)),
            Self::Day1 => Some(now_ms.saturating_sub(DAY_MS)),
            Self::Days7 => Some(now_ms.saturating_sub(7 * DAY_MS)),
            Self::Days30 => Some(now_ms.saturating_sub(30 * DAY_MS)),
            Self::Days90 => Some(now_ms.saturating_sub(90 * DAY_MS)),
            Self::Year => Some(now_ms.saturating_sub(365 * DAY_MS)),
            Self::Forever => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_organisation_limit_rounds_down_to_a_setting() {
        assert_eq!(Retention::Forever.clamped(Some(30)), Retention::Days30);
        assert_eq!(Retention::Year.clamped(Some(364)), Retention::Days90);
        assert_eq!(Retention::Year.clamped(Some(365)), Retention::Year);
        assert_eq!(Retention::Days30.clamped(Some(6)), Retention::Day1);
        assert_eq!(Retention::Forever.clamped(Some(89)), Retention::Days30);
        assert_eq!(Retention::Forever.clamped(Some(0)), Retention::Off);
        assert_eq!(Retention::Days7.clamped(Some(90)), Retention::Days7);
        assert_eq!(Retention::Forever.clamped(None), Retention::Forever);
    }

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
        assert_eq!(Retention::Hour1.cutoff(now), Some(1_000 * DAY_MS - HOUR_MS));
        assert_eq!(Retention::Day1.cutoff(now), Some(999 * DAY_MS));
        assert_eq!(Retention::Days7.cutoff(now), Some(993 * DAY_MS));
        assert_eq!(Retention::Days90.cutoff(now), Some(910 * DAY_MS));
        assert_eq!(Retention::Year.cutoff(now), Some(635 * DAY_MS));
        assert_eq!(Retention::Forever.cutoff(now), None);
        assert_eq!(Retention::Off.cutoff(now), Some(i64::MAX));
    }
}
