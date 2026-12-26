//! What a sound that every user gets has to be like.

use syzygy_engine::Step;
use thiserror::Error;

use super::PEAK;
use crate::sound::SoundSet;

/// The quietest peak that is heard beside the loudest sounds of the kit.
const QUIETEST: f32 = 0.2;
/// How far a level may be off, by rounding.
const ROUNDING: f32 = 1e-4;
/// The loudest last sample that is not heard as a click.
const SILENCE: f32 = 1e-4;
/// The sample rates that sound cards have.
const RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
/// How many times in a second fits the longest wait before a sound is heard: 10 ms.
const WAITS_PER_SECOND: u32 = 100;

/// What is wrong with a sound, for one that comes with the app.
///
/// It is written so that it can follow the name of the sound in a sentence. What
/// somebody makes for themself may sound as they like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Flaw {
    /// One of its samples is no number.
    #[error("is broken: some of it is no sound")]
    Broken,
    /// It would not be heard beside the others.
    #[error("is too quiet next to the kit: turn up its level")]
    Quiet,
    /// It would drown the others.
    #[error("is too loud next to the kit: turn down its level")]
    Loud,
    /// The three strokes do not peak alike. How loud each is, is up to what plays them.
    #[error("has strokes that are not equally loud")]
    Uneven,
    /// It clicks when it is over.
    #[error("is cut off before it has died away")]
    CutOff,
    /// It lags behind its step, in an app for practising timing.
    #[error("is heard too late: give it more stick or click")]
    Late,
    /// A harder stroke is only louder.
    #[error("does not get brighter when it is hit harder: give it more stick or click")]
    Dull,
}

impl Flaw {
    /// The first flaw of a sound, or `None` if it is fit to come with the app.
    /// `sounds` makes it at a sample rate, and it has to be good at each that sound
    /// cards have.
    pub fn of(sounds: impl Fn(u32) -> SoundSet) -> Option<Self> {
        RATES
            .into_iter()
            .find_map(|rate| Self::at(&sounds(rate), rate))
    }

    /// The first flaw of `sounds`, which are at `sample_rate`.
    ///
    /// Below 44.1 kHz there may be no room for the tones that make a harder stroke
    /// brighter, so a good sound can be [`Dull`](Self::Dull) there.
    pub(super) fn at(sounds: &SoundSet, sample_rate: u32) -> Option<Self> {
        Self::check(sounds, sample_rate).err()
    }

    fn check(sounds: &SoundSet, sample_rate: u32) -> Result<(), Self> {
        let loudest = peak(sounds.of(Step::Accent));
        if loudest <= QUIETEST {
            return Err(Self::Quiet);
        }
        if loudest > PEAK + ROUNDING {
            return Err(Self::Loud);
        }
        let wait = usize::try_from(sample_rate / WAITS_PER_SECOND).unwrap_or(usize::MAX);
        // Even the dullest hit must be brighter than the brightest softer hit.
        let mut previous = f32::NEG_INFINITY;
        for step in [Step::Ghost, Step::Stroke, Step::Accent] {
            let sound = sounds.of(step);
            let others = sounds.alternatives(step);
            let length = others.first().map_or(sound.len(), |attack| attack.len());
            let (first, tail) = sound.split_at_checked(length).ok_or(Self::Broken)?;
            // Each alternative joins the same, often much longer, ringing sound.
            let shared = Signal::of(tail)?;
            let mut brightest = 0.0_f32;
            for attack in std::iter::once(first).chain(others.iter().map(AsRef::as_ref)) {
                let contact = Signal::of(attack)?;
                let end = tail.last().or_else(|| attack.last());
                if (contact.peak.max(shared.peak) - loudest).abs() >= ROUNDING {
                    return Err(Self::Uneven);
                }
                if end.is_some_and(|sample| sample.abs() >= SILENCE) {
                    return Err(Self::CutOff);
                }
                if attack
                    .iter()
                    .chain(tail)
                    .take(wait)
                    .all(|x| x.abs() < loudest / 2.0)
                {
                    return Err(Self::Late);
                }
                let boundary = attack
                    .last()
                    .zip(tail.first())
                    .map_or(0.0, |(a, b)| (b - a).powi(2));
                let brightness =
                    (contact.jumps + shared.jumps + boundary) / (contact.power + shared.power);
                if brightness <= previous {
                    return Err(Self::Dull);
                }
                brightest = brightest.max(brightness);
            }
            previous = brightest;
        }
        Ok(())
    }
}

fn peak(sound: &[f32]) -> f32 {
    sound
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}

struct Signal {
    peak: f32,
    power: f32,
    jumps: f32,
}

impl Signal {
    fn of(sound: &[f32]) -> Result<Self, Flaw> {
        if sound.iter().any(|sample| !sample.is_finite()) {
            return Err(Flaw::Broken);
        }
        let after = sound.iter().skip(1);
        Ok(Self {
            peak: peak(sound),
            power: sound.iter().map(|sample| sample.powi(2)).sum(),
            jumps: sound.iter().zip(after).map(|(a, b)| (b - a).powi(2)).sum(),
        })
    }
}

/// How far a sound jumps from sample to sample, for how loud it is.
#[cfg(test)]
pub(super) fn brightness(sound: &[f32]) -> f32 {
    Signal::of(sound).map_or(f32::NAN, |s| s.jumps / s.power)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const RATE: u32 = 1_000;

    /// A stroke with nothing wrong: `high` of its first samples go up and down, then
    /// it dies away.
    fn stroke(high: usize) -> Vec<f32> {
        let up_and_down = (0..high).map(|at| if at % 2 == 0 { 0.4 } else { -0.4 });
        up_and_down.chain([0.4, 0.3, 0.2, 0.1, 0.0]).collect()
    }

    /// Three strokes with nothing wrong, each after `change`, which is told its place
    /// from the ghost stroke at 0 to the accent at 2.
    fn set(change: impl Fn(usize, &mut Vec<f32>)) -> SoundSet {
        let [ghost, stroke, accent] = [(0, 2), (1, 4), (2, 8)].map(|(place, high)| {
            let mut one = stroke(high);
            change(place, &mut one);
            Arc::from(one)
        });
        SoundSet::new(ghost, stroke, accent)
    }

    /// The flaw of three good strokes, after `change` made to the one at `place`.
    fn after(place: usize, change: impl Fn(&mut Vec<f32>)) -> Option<Flaw> {
        let sounds = set(|at, one| {
            if at == place {
                change(one);
            }
        });
        Flaw::at(&sounds, RATE)
    }

    #[test]
    fn the_second_and_third_stick_contacts_have_to_pass_the_same_checks() {
        let flaw = |place: usize, change: fn(&mut Vec<f32>)| {
            let set = SoundSet::from_hits([2, 4, 8].map(|high| {
                let mut hit = stroke(high);
                hit.resize(20, 0.0);
                let mut repeat = hit.clone();
                if high == 2 {
                    change(&mut repeat);
                }
                let mut attacks = [Arc::from(hit.clone()), Arc::from(repeat)];
                attacks.rotate_left(place);
                (Arc::from(hit), Some(attacks))
            }));
            Flaw::at(&set, RATE)
        };
        for place in 0..2 {
            assert_eq!(flaw(place, |_| {}), None);
            assert_eq!(flaw(place, |hit| hit.fill(f32::NAN)), Some(Flaw::Broken));
            assert_eq!(flaw(place, |hit| hit.fill(0.1)), Some(Flaw::Uneven));
            assert_eq!(flaw(place, |hit| hit.rotate_right(10)), Some(Flaw::Late));
            // A single bright ghost must stay below even the softest normal hit.
            assert_eq!(
                flaw(place, |hit| {
                    *hit = stroke(8);
                    hit.resize(20, 0.0);
                }),
                Some(Flaw::Dull)
            );
        }
    }

    #[test]
    fn a_flaw_is_found_in_each_stroke() {
        for place in 0..3 {
            let first = |sample: f32| after(place, |one| one.insert(0, sample));
            let last = |sample: f32| after(place, |one| one.push(sample));
            let silent_for =
                |samples| after(place, |one| drop(one.splice(..0, vec![0.0; samples])));
            assert_eq!(after(place, |_| {}), None);
            assert_eq!(first(f32::NAN), Some(Flaw::Broken), "{place}");
            // What is off by rounding alone is no flaw.
            assert_eq!(first(-0.400_05), None, "{place}");
            assert_eq!(first(-0.400_2), Some(Flaw::Uneven), "{place}");
            assert_eq!(last(0.000_05), None, "{place}");
            assert_eq!(last(0.000_2), Some(Flaw::CutOff), "{place}");
            assert_eq!(last(-0.000_2), Some(Flaw::CutOff), "{place}");
            assert_eq!(silent_for(9), None, "{place}");
            assert_eq!(silent_for(10), Some(Flaw::Late), "{place}");
        }
    }

    #[test]
    fn a_stroke_is_heard_from_half_its_peak_on() {
        let faint = |level: f32| after(2, |one| drop(one.splice(..0, [level, -level].repeat(5))));
        assert_eq!(faint(0.19), Some(Flaw::Late));
        assert_eq!(faint(0.2), None);
        // Up or down makes no difference.
        let down = after(2, |one| {
            one.insert(0, -0.4);
            drop(one.splice(..0, [0.0; 9]));
        });
        assert_eq!(down, None);
    }

    #[test]
    fn a_harder_stroke_has_to_be_brighter_and_not_only_as_bright() {
        assert_eq!(after(0, |one| *one = stroke(4)), Some(Flaw::Dull));
        assert_eq!(after(2, |one| *one = stroke(4)), Some(Flaw::Dull));
    }

    #[test]
    fn a_sound_is_about_as_loud_as_the_kit() {
        let peak = |peak: f32| {
            let louder = |_, one: &mut Vec<f32>| {
                for sample in one {
                    *sample *= peak / 0.4;
                }
            };
            Flaw::at(&set(louder), RATE)
        };
        assert_eq!(peak(0.0), Some(Flaw::Quiet));
        assert_eq!(peak(0.2), Some(Flaw::Quiet));
        assert_eq!(peak(0.201), None);
        assert_eq!(peak(0.450_05), None);
        assert_eq!(peak(0.450_2), Some(Flaw::Loud));
        let nothing = SoundSet::from(Arc::from([]));
        assert_eq!(Flaw::at(&nothing, RATE), Some(Flaw::Quiet));
    }

    #[test]
    fn a_sound_has_to_be_good_at_each_rate() {
        for bad in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
            let made = |rate| {
                set(|_, one| {
                    if rate == bad {
                        one.push(0.01);
                    }
                })
            };
            assert_eq!(Flaw::of(made), Some(Flaw::CutOff), "{bad}");
        }
        // Each is judged by its own clock: this one is heard just in time at all of them.
        let just_in_time = |rate: u32| {
            let silence = usize::try_from(rate / 100).unwrap_or_default() - 1;
            set(|_, one| drop(one.splice(..0, vec![0.0; silence])))
        };
        assert_eq!(Flaw::of(just_in_time), None);
    }
}
