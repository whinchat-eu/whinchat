//! The QR code of a key payload (`whinchat_pgp::payload`) as rows of `0` and `1` for the
//! interface to draw. Drawing only: there is no camera code in this program; a code is
//! read by pasting the text it holds (see `docs/keys-and-trust.md`).

use qrcode::{Color, EcLevel, QrCode};

/// The rows of the code (`size` characters each), without the quiet zone; `None` when the
/// text does not fit a code.
pub fn rows(text: &str) -> Option<Vec<String>> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M).ok()?;
    let size = code.width();
    Some(
        code.to_colors()
            .chunks(size)
            .map(|row| {
                row.iter()
                    .map(|c| if *c == Color::Dark { '1' } else { '0' })
                    .collect()
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payload_fits_a_square_code_with_the_finder_patterns() {
        let text = whinchat_pgp::payload::KeyPayload::encode(
            &"AB".repeat(20),
            Some("Demo Person <demo@example.invalid>"),
        )
        .unwrap();
        let grid = rows(&text).unwrap();
        let n = grid.len();
        assert!((21..=100).contains(&n));
        assert!(grid.iter().all(|r| r.len() == n));
        // The top left finder pattern: a dark 7 x 7 ring.
        assert!(grid[0].starts_with("1111111") && grid[6].starts_with("1111111"));
        // The largest payload still fits.
        let long =
            whinchat_pgp::payload::KeyPayload::encode(&"AB".repeat(32), Some(&"é".repeat(80)))
                .unwrap();
        assert!(rows(&long).is_some());
        assert!(rows(&"x".repeat(5000)).is_none());
    }
}
