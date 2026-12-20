use drumapp_engine::{Beats, Pattern};

/// The longest realignment cycle, in beats, that an export will cover in full.
pub const MAX_CYCLE_BEATS: u64 = 512;

/// How many beats an export covers when the pattern has no usable cycle.
///
/// Patterns whose tracks run at their own tempos can take hours to realign, so
/// they are cut off after this many beats.
pub const FALLBACK_BEATS: u64 = 64;

/// How much music an export covers, in beats.
///
/// This is one full realignment cycle ([`Pattern::cycle`]) when it exists and
/// is at most [`MAX_CYCLE_BEATS`]. Otherwise it is [`FALLBACK_BEATS`].
#[must_use]
pub fn export_span(pattern: &Pattern) -> Beats {
    pattern
        .cycle()
        .filter(|cycle| *cycle <= Beats::from_integer(MAX_CYCLE_BEATS))
        .unwrap_or_else(|| Beats::from_integer(FALLBACK_BEATS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use drumapp_engine::{Instrument, StepDuration, Track};
    use std::error::Error;

    fn track(text: &str, step: StepDuration) -> Result<Track, Box<dyn Error>> {
        Ok(Track {
            instrument: Instrument::Kick,
            cell: text.parse()?,
            step,
        })
    }

    #[test]
    fn showcase_covers_fifteen_beats() -> Result<(), Box<dyn Error>> {
        let pattern = Pattern {
            tracks: vec![
                track("X...", StepDuration::SIXTEENTH)?,
                track("X..", StepDuration::SIXTEENTH)?,
                track("X.xx.", StepDuration::SIXTEENTH)?,
            ],
        };
        assert_eq!(export_span(&pattern), Beats::from_integer(15));
        Ok(())
    }

    #[test]
    fn empty_pattern_uses_the_fallback() {
        assert_eq!(
            export_span(&Pattern::default()),
            Beats::from_integer(FALLBACK_BEATS)
        );
    }

    #[test]
    fn a_very_long_cycle_uses_the_fallback() -> Result<(), Box<dyn Error>> {
        // A step of 1000/7 beat only realigns with the quarter note after 1000 beats.
        let pattern = Pattern {
            tracks: vec![
                track("X", StepDuration::QUARTER)?,
                track("X", StepDuration::new(1000, 7)?)?,
            ],
        };
        assert!(
            pattern
                .cycle()
                .is_some_and(|c| c > Beats::from_integer(MAX_CYCLE_BEATS))
        );
        assert_eq!(export_span(&pattern), Beats::from_integer(FALLBACK_BEATS));
        Ok(())
    }
}
