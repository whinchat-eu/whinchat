//! Ids that stay unique across backends: `<backend index>:<raw id>`.
//!
//! The raw id may contain colons; only the first one separates.

/// The id the UI sees for the raw `raw` of backend number `backend`.
pub fn encode(backend: usize, raw: &str) -> String {
    format!("{backend}:{raw}")
}

/// Backend number and raw id of an id made by [`encode`].
pub fn decode(id: &str) -> Option<(usize, &str)> {
    let (index, raw) = id.split_once(':')?;
    if index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((index.parse().ok()?, raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_keeps_colons_and_empty_ids() {
        for (b, raw) in [(0, "a"), (12, "19:abc@thread.v2"), (3, ""), (0, ":x")] {
            let id = encode(b, raw);
            assert_eq!(decode(&id), Some((b, raw)));
        }
    }

    #[test]
    fn same_raw_id_differs_between_backends() {
        assert_ne!(encode(0, "c1"), encode(1, "c1"));
    }

    #[test]
    fn bad_ids_do_not_decode() {
        for id in [
            "",
            "x",
            "c1",
            ":c1",
            "+1:c",
            "-1:c",
            "a:c",
            "99999999999999999999999:c",
        ] {
            assert_eq!(decode(id), None, "{id}");
        }
    }
}
