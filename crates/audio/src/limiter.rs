//! The limiter that closes the signal chain, for live playback and for export.
//!
//! The mix is not clipped on its way: tracks add up, the equalizers boost and
//! the master volume brings the level down again, so a peak above full scale
//! in the middle of the chain is harmless. Only the very end has to fit in
//! `-1.0..=1.0`, and [`limit`] does that without the harsh sound of a hard clip.

/// Up to this level (in magnitude) [`limit`] leaves a sample exactly as it is.
pub const LIMITER_THRESHOLD: f32 = 0.9;

/// Fits one sample into `-1.0..=1.0`.
///
/// A sample whose magnitude is at most [`LIMITER_THRESHOLD`] is returned
/// bit for bit. Above it the level bends along a `tanh` curve that joins the
/// straight part with the same slope (so there is no kink) and approaches
/// full scale without ever passing it. NaN becomes silence and an infinity
/// becomes full scale. Nothing here allocates or keeps a state, so it is safe
/// on the audio thread.
#[must_use]
pub fn limit(sample: f32) -> f32 {
    if sample.is_nan() {
        return 0.0;
    }
    let level = sample.abs();
    if level <= LIMITER_THRESHOLD {
        return sample;
    }
    let room = 1.0 - LIMITER_THRESHOLD;
    let bent = room.mul_add(
        ((level - LIMITER_THRESHOLD) / room).tanh(),
        LIMITER_THRESHOLD,
    );
    // Rounding may land a hair above 1 where the curve is flat.
    bent.min(1.0).copysign(sample)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_the_threshold_nothing_changes_at_all() {
        for sample in [0.0, -0.0, 0.1, -0.5, 0.9, -0.9, 1.0e-30, -1.0e-30] {
            assert_eq!(limit(sample).to_bits(), f32::to_bits(sample));
        }
    }

    #[test]
    fn above_the_threshold_it_bends_but_never_reaches_beyond_full_scale() {
        for sample in [0.91, 1.0, 1.6, 10.0, 1.0e6, f32::MAX, f32::INFINITY] {
            let out = limit(sample);
            assert!(out > LIMITER_THRESHOLD && out <= 1.0, "{sample} gave {out}");
            assert_eq!(limit(-sample).to_bits(), (-out).to_bits());
        }
        assert!(limit(1.0) < 1.0);
    }

    #[test]
    fn the_curve_only_rises_and_has_no_step_at_the_threshold() {
        let mut previous = limit(0.0);
        let mut input = 0.0_f32;
        while input < 20.0 {
            input += 0.001;
            let out = limit(input);
            assert!(out >= previous, "{input}");
            previous = out;
        }
        let above = limit(LIMITER_THRESHOLD + 1.0e-4) - LIMITER_THRESHOLD;
        assert!((above - 1.0e-4).abs() < 1.0e-6, "slope is not 1: {above}");
    }

    #[test]
    fn not_a_number_becomes_silence_and_infinity_full_scale() {
        assert_eq!(limit(f32::NAN).to_bits(), 0.0_f32.to_bits());
        assert_eq!(limit(f32::INFINITY).to_bits(), 1.0_f32.to_bits());
        assert_eq!(limit(f32::NEG_INFINITY).to_bits(), (-1.0_f32).to_bits());
    }
}
