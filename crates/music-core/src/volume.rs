//! Volume curve (decisions.md T5): gain = `(volume / 100)^2.5`.

/// The loudest value a [`crate::model::PlayerState`] may hold.
pub const MAX_VOLUME: u8 = 100;

/// Perceptual volume to linear gain. Values above 100 are clamped.
pub fn volume_to_gain(volume: u8) -> f32 {
    let fraction = volume.min(MAX_VOLUME) as f32 / MAX_VOLUME as f32;
    fraction.powf(2.5)
}

/// Gain actually applied by the sink: muting keeps the volume value but makes
/// the gain zero (decisions.md §6.2).
pub fn effective_gain(volume: u8, muted: bool) -> f32 {
    if muted {
        0.0
    } else {
        volume_to_gain(volume)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-6,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn volume_curve_matches_table() {
        let cases = [
            (0_u8, 0.0_f32),
            (1, 0.000_01),
            (50, 0.176_776_7),
            (100, 1.0),
        ];
        for (volume, expected) in cases {
            assert_close(volume_to_gain(volume), expected);
        }
    }

    #[test]
    fn volume_is_clamped_above_100() {
        assert_close(volume_to_gain(101), 1.0);
        assert_close(volume_to_gain(255), 1.0);
    }

    #[test]
    fn muting_keeps_the_volume_but_zeroes_the_gain() {
        for volume in [0_u8, 1, 50, 72, 100] {
            assert_eq!(effective_gain(volume, true), 0.0);
            assert_close(effective_gain(volume, false), volume_to_gain(volume));
        }
    }
}
