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
///     level: 1.0,
///     ..Drum::default()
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
        // Decoding the kit itself must not depend on a kit preset.
        let mut design = [
            Self::Drum(Drum::default()),
            Self::Bell(Bell::default()),
            Self::Cymbal(Cymbal::default()),
        ]
        .into_iter()
        .find(|design| design.kind() == kind)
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

    /// Whether this sound needs the Body knob to be reproduced.
    #[must_use]
    pub fn uses_body(&self) -> bool {
        let body = match self {
            Self::Drum(drum) => drum.body,
            Self::Bell(bell) => bell.body,
            Self::Cymbal(cymbal) => cymbal.body,
        };
        body > 0.0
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
    use super::{Bell, Cymbal, Design, Drum};
    use crate::sound::SoundSet;
    use crate::synth::flaw;
    use syzygy_engine::Step;

    // Fixed inputs keep the knob tests independent of retuning the kit.
    pub const DRUM: Drum = Drum {
        pitch_hz: 110.0,
        seconds: 0.7,
        drop: 0.2,
        overtones: 0.7,
        click: 0.25,
        wires: 0.0,
        brightness: 0.35,
        punch: 0.3,
        body: 0.0,
        level: 1.0,
    };
    pub const BELL: Bell = Bell {
        pitch_hz: 612.0,
        seconds: 1.5,
        clank: 0.0,
        overtones: 1.0,
        stick: 0.3,
        brightness: 0.45,
        body: 0.0,
        level: 0.75,
    };
    pub const CYMBAL: Cymbal = Cymbal {
        seconds: 2.0,
        brightness: 0.5,
        stick: 0.8,
        ping: 0.4,
        wash: 0.4,
        ring: 0.0,
        body: 0.0,
        level: 0.95,
    };

    pub const EXAMPLES: [Design; 3] = [
        Design::Drum(DRUM),
        Design::Bell(BELL),
        Design::Cymbal(CYMBAL),
    ];

    pub fn energy(sound: &[f32]) -> f32 {
        sound.iter().map(|sample| sample.powi(2)).sum()
    }

    /// How bright the accent is.
    pub fn brightness(sounds: &SoundSet) -> f32 {
        flaw::brightness(sounds.of(Step::Accent))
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
    use super::testing::{BELL, CYMBAL, DRUM, EXAMPLES, assert_unbroken, energy};
    use super::*;
    use crate::sound::Contact;
    use crate::synth::{Flaw, flaw};
    use syzygy_engine::Step;

    #[test]
    fn zero_level_shares_one_silent_tail_at_all_strengths() -> Result<(), DesignError> {
        for level in [0.0, -0.0] {
            let cymbal = Design::from_knobs("cymbal", [("level", level), ("seconds", 6.0)])?;
            let set = cymbal.sounds(48_000);
            assert_eq!(set.frames(), 288_000);
            let one = set.of(Step::Accent);
            assert!(one.iter().all(|v| v.abs() <= f32::EPSILON));
            for step in [Step::Ghost, Step::Stroke] {
                assert!(std::sync::Arc::ptr_eq(one, set.of(step)));
            }
        }
        Ok(())
    }

    #[test]
    fn a_tiny_nonzero_layer_still_makes_finite_samples() -> Result<(), DesignError> {
        for layer in ["body", "stick", "wash"] {
            let design = Design::from_knobs("cymbal", [(layer, 1e-40), ("level", 1.0)])?;
            let sounds = design.sounds(48_000);
            for step in [Step::Ghost, Step::Stroke, Step::Accent] {
                let samples = sounds.of(step);
                assert!(samples.iter().all(|v| v.abs() <= 1.0), "{layer} {step:?}");
                for contact in [Contact::Second, Contact::Third] {
                    if let Some(attack) = sounds.attack(step, contact) {
                        assert!(attack.iter().all(|v| v.abs() <= 1.0), "{layer} {step:?}");
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn each_factory_can_make_a_good_sound() {
        for start in EXAMPLES {
            assert_unbroken(start);
            assert_eq!(Flaw::of(|rate| start.sounds(rate)), None, "{start:?}");
            // At a low rate there is no room for the high tones, and nothing else is wrong.
            let flaw = Flaw::at(&start.sounds(8_000), 8_000);
            assert!(
                matches!(flaw, None | Some(Flaw::Dull)),
                "{start:?}: {flaw:?}"
            );
        }
    }

    #[test]
    fn changes_made_in_two_places_both_count() {
        let before = BELL;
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
        let drum = Design::Drum(DRUM);
        assert_eq!(one.with_changes(start, drum), drum);
        assert_eq!(drum.with_changes(start, one), one);
        assert_eq!(drum.with_changes(start, start), drum);
    }

    #[test]
    fn a_design_can_be_told_by_its_kind_and_its_knobs() {
        for mut design in EXAMPLES {
            let name = design.kind();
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
    fn body_adds_resonance_to_each_kind_without_changing_length_or_peak()
    -> Result<(), Box<dyn std::error::Error>> {
        for mut plain in EXAMPLES {
            let name = plain.kind();
            let set_body = |design: &mut Design, value| -> Result<(), &'static str> {
                let knob = design
                    .knobs()
                    .into_iter()
                    .find(|k| k.id == "body")
                    .ok_or("no Body knob")?;
                *knob.value = value;
                Ok(())
            };
            set_body(&mut plain, 0.0)?;
            let mut full = plain;
            set_body(&mut full, 1.0)?;
            let (before, after) = (plain.sounds(48_000), full.sounds(48_000));
            for step in [Step::Ghost, Step::Stroke, Step::Accent] {
                let (dry, resonant) = (before.of(step), after.of(step));
                assert_eq!(dry.len(), resonant.len(), "{name}");
                let peak = |s: &[f32]| s.iter().fold(0.0_f32, |p, v| p.max(v.abs()));
                assert!((peak(dry) - peak(resonant)).abs() < 1e-5, "{name}");
                let change: f32 = dry
                    .iter()
                    .zip(resonant.iter())
                    .map(|(a, b)| (a - b).powi(2))
                    .sum();
                assert!(change > 0.01 * energy(dry), "{name} {step:?}");
            }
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
    fn knobs_have_ids_of_their_own_and_their_units_match_the_ranges() {
        for mut start in EXAMPLES {
            let name = start.kind();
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
                "pitch_hz seconds drop overtones click wires brightness punch body level",
            ),
            (
                "bell",
                "pitch_hz seconds clank overtones stick brightness body level",
            ),
            (
                "cymbal",
                "seconds brightness stick ping wash ring body level",
            ),
        ];
        for (kind, ids) in released {
            let values = ids.split(' ').map(|id| (id, 1.0));
            let known = values.filter(|(id, _)| *id != "pitch_hz");
            assert!(Design::from_knobs(kind, known).is_ok(), "{kind}");
            let pitched = Design::from_knobs(kind, [("pitch_hz", 200.0)]).is_ok();
            assert_eq!(pitched, ids.contains("pitch_hz"), "{kind}");
        }
    }

    /// The kit and every instrument that somebody made are knob settings, so what
    /// becomes of those is what they hear. Whoever changes one of these numbers
    /// changes that, also in patterns that are saved already.
    #[test]
    fn what_was_made_before_a_release_sounds_the_same_after_it() -> Result<(), DesignError> {
        // Without a knob that was added later, as in the files from before it.
        let drum = [
            ("pitch_hz", 110.0),
            ("seconds", 0.4),
            ("drop", 0.4),
            ("overtones", 0.6),
            ("click", 0.5),
            ("wires", 0.3),
            ("brightness", 0.4),
            ("punch", 0.5),
            ("level", 0.8),
        ];
        let bell = [
            ("pitch_hz", 600.0),
            ("seconds", 0.4),
            ("clank", 0.4),
            ("overtones", 0.6),
            ("stick", 0.5),
            ("brightness", 0.4),
            ("level", 0.8),
        ];
        let cymbal = [
            ("seconds", 0.8),
            ("brightness", 0.4),
            ("stick", 0.5),
            ("ping", 0.4),
            ("wash", 0.3),
            ("ring", 0.6),
            ("level", 0.8),
        ];
        // How loud and how bright a ghost stroke, a stroke and an accent are.
        let drum = (
            Design::from_knobs("drum", drum)?,
            [
                [39.2117, 0.016_753],
                [39.7895, 0.040_240],
                [58.3736, 0.084_811],
            ],
        );
        let bell = (
            Design::from_knobs("bell", bell)?,
            [
                [46.3437, 0.009_354],
                [44.8000, 0.015_801],
                [31.7811, 0.030_761],
            ],
        );
        let cymbal = (
            Design::from_knobs("cymbal", cymbal)?,
            [
                [47.9966, 0.391_43],
                [65.0769, 0.506_45],
                [74.4908, 0.619_07],
            ],
        );
        for (design, expected) in [drum, bell, cymbal] {
            let sounds = design.sounds(48_000);
            let heard = [Step::Ghost, Step::Stroke, Step::Accent].map(|step| {
                let sound = sounds.of(step);
                [energy(sound), flaw::brightness(sound)]
            });
            // Other machines round the last digits differently.
            let near = |(now, before): (&f32, &f32)| (now / before - 1.0).abs() < 1e-3;
            let same = heard.as_flattened().iter().zip(expected.as_flattened());
            assert!(same.into_iter().all(near), "{design:?}: {heard:?}");
        }
        Ok(())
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
            ..CYMBAL
        });
        let none = Design::Cymbal(Cymbal {
            wash: 0.0,
            ..CYMBAL
        });
        assert_eq!(broken.sounds(8_000), none.sounds(8_000));
    }
}
