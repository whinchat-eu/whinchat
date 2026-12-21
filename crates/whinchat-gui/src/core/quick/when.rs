//! The times a reminder can be set to, as moments in milliseconds since the epoch. Pure
//! functions of the clock's time and the offset of the local time zone.

const MIN_MS: i64 = 60_000;
const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// "This evening" is 18:00, "tomorrow morning" 08:00 local time.
pub const EVENING_HOUR: i64 = 18;
pub const MORNING_HOUR: i64 = 8;

/// The next moment after `now_ms` at `hour`:00 local time.
fn next_at(now_ms: i64, offset_secs: i32, hour: i64) -> i64 {
    let offset = i64::from(offset_secs) * 1000;
    let local = now_ms + offset;
    let mut target = local.div_euclid(DAY_MS) * DAY_MS + hour * HOUR_MS;
    if target <= local {
        target += DAY_MS;
    }
    target - offset
}

/// A named choice. `None` for a name that is not one (the custom time comes as a number).
pub fn preset(name: &str, now_ms: i64, offset_secs: i32) -> Option<i64> {
    match name {
        "10m" => Some(now_ms + 10 * MIN_MS),
        "1h" => Some(now_ms + HOUR_MS),
        "3h" => Some(now_ms + 3 * HOUR_MS),
        // Evening that has passed means tomorrow evening.
        "evening" => Some(next_at(now_ms, offset_secs, EVENING_HOUR)),
        "tomorrow" => {
            // "Tomorrow morning" is never earlier than the next morning, even at 03:00.
            let m = next_at(now_ms, offset_secs, MORNING_HOUR);
            let offset = i64::from(offset_secs) * 1000;
            let same_day = (m + offset).div_euclid(DAY_MS) == (now_ms + offset).div_euclid(DAY_MS);
            Some(if same_day { m + DAY_MS } else { m })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-21 10:00:00 UTC
    const T: i64 = 1_797_847_200_000;

    #[test]
    fn relative_presets() {
        assert_eq!(preset("10m", T, 0), Some(T + 600_000));
        assert_eq!(preset("1h", T, 0), Some(T + HOUR_MS));
        assert_eq!(preset("3h", T, 0), Some(T + 3 * HOUR_MS));
        assert_eq!(preset("custom", T, 0), None);
        assert_eq!(preset("", T, 0), None);
    }

    #[test]
    fn this_evening_is_today_until_it_has_passed() {
        assert_eq!(preset("evening", T, 0), Some(T + 8 * HOUR_MS));
        // At 18:00 sharp and later it is tomorrow's evening.
        assert_eq!(
            preset("evening", T + 8 * HOUR_MS, 0),
            Some(T + 32 * HOUR_MS)
        );
        assert_eq!(
            preset("evening", T + 20 * HOUR_MS, 0),
            Some(T + 32 * HOUR_MS)
        );
        // In a zone two hours ahead it is 12:00 now and the evening is 16:00 UTC.
        assert_eq!(preset("evening", T, 7200), Some(T + 6 * HOUR_MS));
        // West of Greenwich the day started later.
        assert_eq!(preset("evening", T, -5 * 3600), Some(T + 13 * HOUR_MS));
    }

    #[test]
    fn tomorrow_morning_is_always_the_next_day() {
        assert_eq!(preset("tomorrow", T, 0), Some(T + 22 * HOUR_MS));
        // At 03:00 local the next 08:00 is today; tomorrow morning still means the next day.
        let night = T - 7 * HOUR_MS;
        assert_eq!(preset("tomorrow", night, 0), Some(night + 29 * HOUR_MS));
        let m = preset("tomorrow", T, 3600).unwrap();
        assert_eq!((m + 3_600_000).rem_euclid(DAY_MS), 8 * HOUR_MS);
    }
}
