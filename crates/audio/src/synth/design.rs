//! The factories: an instrument is described by a few knobs that are named
//! after what one hears, and its factory works out the whole recipe.
//!
//! There is one for each kind of instrument, and nothing outside this folder
//! needs to know which kinds there are: whoever shows, saves or plays a
//! [`Design`] asks it for its knobs. `CONTRIBUTING.md` shows how to add a kind.

mod bell;
mod cymbal;
mod drum;
mod knob;

pub use bell::Bell;
pub use cymbal::Cymbal;
pub use drum::Drum;
pub use knob::{Knob, Unit};

use crate::sound::SoundSet;

/// An instrument that is made from a few knobs.
///
/// ```
/// use syzygy_audio::{Design, Drum};
///
/// let boomy = Design::Drum(Drum {
///     pitch_hz: 45.0,
///     seconds: 1.0,
///     ..Drum::KICK
/// });
/// assert!(boomy.sounds(48_000).frames() >= 48_000);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Design {
    /// Anything with a head: a kick, a snare, a tom.
    Drum(Drum),
    /// Small, thick metal with a pitch: a cowbell, the bell of a ride.
    Bell(Bell),
    /// Thin metal that hisses: a ride, a hi-hat, a crash.
    Cymbal(Cymbal),
}

/// What each kind of instrument can do. [`Design`] hands everything on to this.
trait Factory {
    /// What saved files call this kind. It never changes after a release.
    fn kind(&self) -> &'static str;

    /// Its knobs, in the order they are shown.
    ///
    /// A saved file from before a knob existed is read as if that knob stood at
    /// its lowest, so a new one has to change nothing there.
    fn knobs(&mut self) -> Vec<Knob<'_>>;

    /// Makes the sounds. Every knob is inside its range.
    fn sounds(&self, sample_rate: u32) -> SoundSet;
}

/// Why something is not a [`Design`].
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DesignError {
    /// There is no such kind of instrument.
    #[error("unknown kind of instrument \"{0}\"")]
    UnknownKind(String),
    /// This kind of instrument has no such knob.
    #[error("a {kind} has no knob called \"{knob}\"")]
    UnknownKnob {
        /// The kind of instrument.
        kind: &'static str,
        /// What the knob was called.
        knob: String,
    },
    /// A knob is turned further than it goes.
    #[error("{knob} {value} is not between {low} and {high}")]
    OutOfRange {
        /// The [`id`](Knob::id) of the knob.
        knob: &'static str,
        /// Where it would stand.
        value: f64,
        /// The lowest it goes.
        low: f64,
        /// The highest it goes.
        high: f64,
    },
}

impl Design {
    /// One of each instrument that the factories know well, to start from. Every
    /// kind has at least one.
    pub const STARTS: [(&'static str, Self); 7] = [
        ("Kick", Self::Drum(Drum::KICK)),
        ("Snare", Self::Drum(Drum::SNARE)),
        ("Tom", Self::Drum(Drum::TOM)),
        ("Hi-hat", Self::Cymbal(Cymbal::HI_HAT)),
        ("Ride", Self::Cymbal(Cymbal::RIDE)),
        ("Ride bell", Self::Bell(Bell::RIDE_BELL)),
        ("Cowbell", Self::Bell(Bell::COWBELL)),
    ];

    /// The design of this [`kind`](Self::kind) with its knobs at `values`, by
    /// their [`id`](Knob::id). A knob that is left out stands at its lowest.
    ///
    /// # Errors
    ///
    /// Returns a [`DesignError`] for a kind or a knob that does not exist, and
    /// for a value outside a knob's range.
    pub fn from_knobs<'a>(
        kind: &str,
        values: impl IntoIterator<Item = (&'a str, f64)>,
    ) -> Result<Self, DesignError> {
        let (_, mut design) = Self::STARTS
            .into_iter()
            .find(|(_, start)| start.kind() == kind)
            .ok_or_else(|| DesignError::UnknownKind(kind.to_owned()))?;
        let kind = design.kind();
        let mut knobs = design.knobs();
        for knob in &mut knobs {
            *knob.value = *knob.range.start();
        }
        for (id, value) in values {
            let knob = knobs.iter_mut().find(|knob| knob.id == id).ok_or_else(|| {
                DesignError::UnknownKnob {
                    kind,
                    knob: id.to_owned(),
                }
            })?;
            if !knob.range.contains(&value) {
                return Err(DesignError::OutOfRange {
                    knob: knob.id,
                    value,
                    low: *knob.range.start(),
                    high: *knob.range.end(),
                });
            }
            *knob.value = value;
        }
        Ok(design)
    }

    /// The factory that makes it.
    fn factory(&self) -> &dyn Factory {
        match self {
            Self::Drum(drum) => drum,
            Self::Bell(bell) => bell,
            Self::Cymbal(cymbal) => cymbal,
        }
    }

    /// The factory that makes it, to turn its knobs.
    fn factory_mut(&mut self) -> &mut dyn Factory {
        match self {
            Self::Drum(drum) => drum,
            Self::Bell(bell) => bell,
            Self::Cymbal(cymbal) => cymbal,
        }
    }

    /// What kind of instrument it is, as saved files call it.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        self.factory().kind()
    }

    /// Its knobs, in the order to show them. Turning one changes the design.
    pub fn knobs(&mut self) -> Vec<Knob<'_>> {
        self.factory_mut().knobs()
    }

    /// This design with each knob that differs between `before` and `now` standing
    /// where it does in `now`, or `now` itself if these are not of one kind.
    #[must_use]
    pub fn with_changes(mut self, mut before: Self, mut now: Self) -> Self {
        if before == now {
            return self;
        }
        if self.kind() != now.kind() || before.kind() != now.kind() {
            return now;
        }
        let changes = before.knobs().into_iter().zip(now.knobs());
        for (knob, (before, now)) in self.knobs().into_iter().zip(changes) {
            if before.value.to_bits() != now.value.to_bits() {
                *knob.value = *now.value;
            }
        }
        self
    }

    /// The same design with every knob inside its range: one that is outside
    /// goes to the nearest end.
    #[must_use]
    pub fn settled(mut self) -> Self {
        for mut knob in self.knobs() {
            knob.settle();
        }
        self
    }

    /// Its ghost stroke, stroke and accent, as [`settled`](Self::settled).
    ///
    /// Making them takes some milliseconds, so this is not for the audio thread.
    #[must_use]
    pub fn sounds(&self, sample_rate: u32) -> SoundSet {
        self.settled().factory().sounds(sample_rate)
    }
}

#[cfg(test)]
mod testing {
    use super::Design;
    use crate::sound::SoundSet;
    use syzygy_engine::Step;

    pub fn energy(sound: &[f32]) -> f32 {
        sound.iter().map(|sample| sample.powi(2)).sum()
    }

    /// How far a sound jumps from sample to sample, for how loud it is.
    pub fn jumpiness(sound: &[f32]) -> f32 {
        let after = sound.iter().skip(1);
        let jumps: f32 = sound.iter().zip(after).map(|(a, b)| (a - b).powi(2)).sum();
        jumps / energy(sound)
    }

    /// How bright the accent is.
    pub fn brightness(sounds: &SoundSet) -> f32 {
        jumpiness(sounds.of(Step::Accent))
    }

    /// The share of the accent's energy that comes after its first `frames`.
    pub fn tail(sounds: &SoundSet, frames: usize) -> f32 {
        let accent = sounds.of(Step::Accent);
        energy(accent.get(frames..).unwrap_or_default()) / energy(accent)
    }

    /// Checks that a design is a sound, and not a broken one. A low rate is the
    /// harder case, since there is less room for high tones, and it is quick.
    pub fn assert_unbroken(design: Design) {
        for rate in [0, 8_000] {
            let sounds = design.sounds(rate);
            for step in [Step::Ghost, Step::Stroke, Step::Accent] {
                let mut samples = sounds.of(step).iter();
                assert!(
                    samples.all(|sample| sample.abs() <= 1.0),
                    "{design:?} at {rate}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{assert_unbroken, jumpiness};
    use super::*;
    use syzygy_engine::Step;

    #[test]
    fn every_start_is_a_good_drum_kit_sound() {
        for (_, start) in Design::STARTS {
            assert_unbroken(start);
            let sounds = start.sounds(48_000);
            // A harder hit is brighter, and not only louder.
            let [ghost, stroke, accent] =
                [Step::Ghost, Step::Stroke, Step::Accent].map(|step| jumpiness(sounds.of(step)));
            assert!(
                ghost < stroke && stroke < accent,
                "{start:?}: {ghost} {stroke} {accent}"
            );
        }
    }

    #[test]
    fn changes_made_in_two_places_both_count() {
        let before = Bell::COWBELL;
        let bell = |clank, stick| {
            Design::Bell(Bell {
                clank,
                stick,
                ..before
            })
        };
        let start = Design::Bell(before);
        let (one, other) = (bell(0.11, before.stick), bell(before.clank, 0.22));
        assert_eq!(one.with_changes(start, other), bell(0.11, 0.22));
        assert_eq!(one.with_changes(start, start), one);
        // The knobs of another kind are other knobs.
        let drum = Design::Drum(Drum::KICK);
        assert_eq!(one.with_changes(start, drum), drum);
        assert_eq!(drum.with_changes(start, one), one);
        assert_eq!(drum.with_changes(start, start), drum);
    }

    #[test]
    fn a_design_can_be_told_by_its_kind_and_its_knobs() {
        for (name, mut design) in Design::STARTS {
            let kind = design.kind();
            let values: Vec<_> = design
                .knobs()
                .iter()
                .map(|knob| (knob.id, *knob.value))
                .collect();
            assert_eq!(Design::from_knobs(kind, values), Ok(design), "{name}");
        }
    }

    #[test]
    fn a_knob_that_is_left_out_stands_at_its_lowest() -> Result<(), DesignError> {
        let mut bell = Design::from_knobs("bell", [("clank", 0.5)])?;
        for knob in bell.knobs() {
            let expected = if knob.id == "clank" {
                0.5
            } else {
                *knob.range.start()
            };
            assert!((*knob.value - expected).abs() < f64::EPSILON, "{knob:?}");
        }
        Ok(())
    }

    #[test]
    fn what_is_not_a_design_is_refused_with_a_reason() {
        let refused = |kind, knob| {
            let result = Design::from_knobs(kind, [knob]);
            result.err().map(|error| error.to_string())
        };
        assert_eq!(
            refused("gong", ("level", 1.0)).as_deref(),
            Some("unknown kind of instrument \"gong\"")
        );
        assert_eq!(
            refused("bell", ("wires", 1.0)).as_deref(),
            Some("a bell has no knob called \"wires\"")
        );
        assert_eq!(
            refused("drum", ("pitch_hz", 5.0)).as_deref(),
            Some("pitch_hz 5 is not between 25 and 600")
        );
        assert!(refused("drum", ("level", f64::NAN)).is_some());
    }

    #[test]
    fn knobs_have_ids_of_their_own_and_starts_stand_inside_the_ranges() {
        for (name, mut start) in Design::STARTS {
            let knobs = start.knobs();
            let ids: std::collections::HashSet<_> = knobs.iter().map(|knob| knob.id).collect();
            assert_eq!(ids.len(), knobs.len(), "{name}");
            for knob in knobs {
                assert!(knob.range.contains(knob.value), "{name}: {knob:?}");
                assert_eq!(knob.unit == Unit::Share, knob.range == (0.0..=1.0));
            }
        }
    }

    #[test]
    fn the_kinds_and_knobs_of_released_designs_stay_as_they_are() {
        // Files that people have saved depend on these.
        let released = [
            (
                "drum",
                "pitch_hz seconds drop overtones click wires brightness punch level",
            ),
            (
                "bell",
                "pitch_hz seconds clank overtones stick brightness level",
            ),
            ("cymbal", "seconds brightness stick ping wash ring level"),
        ];
        for (kind, ids) in released {
            let values = ids.split(' ').map(|id| (id, 1.0));
            let known = values.filter(|(id, _)| *id != "pitch_hz");
            assert!(Design::from_knobs(kind, known).is_ok(), "{kind}");
            let pitched = Design::from_knobs(kind, [("pitch_hz", 200.0)]).is_ok();
            assert_eq!(pitched, ids.contains("pitch_hz"), "{kind}");
        }
    }

    #[test]
    fn the_ranges_of_released_knobs_never_get_smaller() {
        // Files that people have saved can have a knob at either end.
        let released = [
            ("drum", "seconds", 0.05, 3.0),
            ("drum", "pitch_hz", 25.0, 600.0),
            ("bell", "seconds", 0.05, 4.0),
            ("bell", "pitch_hz", 100.0, 3_000.0),
            ("cymbal", "seconds", 0.05, 6.0),
        ];
        for (kind, knob, low, high) in released {
            for value in [low, high] {
                let design = Design::from_knobs(kind, [(knob, value)]);
                assert!(design.is_ok(), "{kind} {knob} {value}");
            }
        }
    }

    #[test]
    fn a_knob_that_is_not_a_number_counts_as_its_lowest() {
        let broken = Design::Cymbal(Cymbal {
            wash: f64::NAN,
            ..Cymbal::HI_HAT
        });
        let none = Design::Cymbal(Cymbal {
            wash: 0.0,
            ..Cymbal::HI_HAT
        });
        assert_eq!(broken.sounds(8_000), none.sounds(8_000));
    }
}
