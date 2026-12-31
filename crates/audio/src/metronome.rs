//! The metronome: a click on every beat, and a bar or two of them before the tracks
//! start.
//!
//! It helps somebody to practise and is no part of a pattern. Only playback has one:
//! no file that is exported does.

use syzygy_engine::{BeatsPerBar, Step};

use crate::sound::Sound;
use crate::synth::Bell;

/// What a click sounds like.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ClickSound {
    /// A short, high tick.
    #[default]
    Click,
    /// A hollow knock.
    WoodBlock,
    /// An electronic tone.
    Beep,
}

impl ClickSound {
    /// Every sound, in the order a menu shows them.
    pub const ALL: [Self; 3] = syzygy_engine::all_variants!(ClickSound: Click, WoodBlock, Beep);

    /// The human-readable name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Click => "Click",
            Self::WoodBlock => "Wood block",
            Self::Beep => "Beep",
        }
    }

    /// How it is made: for the first beat of a bar, and for the others, which are lower.
    const fn designs(self) -> [Bell; 2] {
        let (first, others_hz) = match self {
            Self::Click => (CLICK, 1_500.0),
            Self::WoodBlock => (WOOD_BLOCK, 860.0),
            Self::Beep => (BEEP, 1_000.0),
        };
        let others = Bell {
            pitch_hz: others_hz,
            ..first
        };
        [first, others]
    }
}

/// The tick of the first beat.
const CLICK: Bell = Bell {
    pitch_hz: 2_000.0,
    seconds: 0.07,
    clank: 0.3,
    overtones: 0.2,
    stick: 0.4,
    brightness: 0.7,
    body: 0.0,
    level: 1.0,
};
/// The knock of the first beat.
const WOOD_BLOCK: Bell = Bell {
    pitch_hz: 1_150.0,
    seconds: 0.07,
    clank: 1.0,
    overtones: 0.4,
    stick: 0.25,
    brightness: 0.4,
    body: 0.0,
    level: 1.0,
};
/// The tone of the first beat.
const BEEP: Bell = Bell {
    pitch_hz: 1_500.0,
    seconds: 0.1,
    clank: 0.0,
    overtones: 0.0,
    stick: 0.0,
    brightness: 0.5,
    body: 0.0,
    level: 1.0,
};

/// How long the metronome counts before the tracks start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CountIn {
    /// Not at all: the tracks start at once.
    Off,
    /// For one bar.
    #[default]
    OneBar,
    /// For two bars.
    TwoBars,
}

impl CountIn {
    /// Every length, in the order a menu shows them.
    pub const ALL: [Self; 3] = syzygy_engine::all_variants!(CountIn: Off, OneBar, TwoBars);

    /// The human-readable name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::OneBar => "1 bar",
            Self::TwoBars => "2 bars",
        }
    }

    const fn bars(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::OneBar => 1,
            Self::TwoBars => 2,
        }
    }
}

/// The last pair of clicks made for playback. Only the sound and the sample
/// rate affect the samples. A volume slider can send many settings in a row.
#[derive(Debug, Default)]
pub struct ClickCache {
    pair: Option<(ClickSound, u32, [Sound; 2])>,
}

impl ClickCache {
    /// Like [`Metronome::new`], sharing both buffers while the sound and rate
    /// stay the same. A new pair takes time and memory, so call this off the
    /// audio thread.
    #[must_use]
    pub fn metronome(
        &mut self,
        sound: ClickSound,
        sample_rate: u32,
        gain: f32,
        beats_per_bar: BeatsPerBar,
        count_in: CountIn,
    ) -> Metronome {
        let [first, others] = match &self.pair {
            Some((known, rate, pair)) if *known == sound && *rate == sample_rate => pair.clone(),
            _ => {
                let pair = sound.designs().map(|design| design.click(sample_rate));
                self.pair = Some((sound, sample_rate, pair.clone()));
                pair
            }
        };
        Metronome {
            sound,
            first,
            others,
            gain,
            beats_per_bar,
            count_in,
            while_playing: true,
        }
    }
}

/// A metronome that is switched on, with its clicks made.
#[derive(Debug, Clone, PartialEq)]
pub struct Metronome {
    sound: ClickSound,
    /// The click of the first beat of a bar.
    first: Sound,
    /// The click of every other beat.
    others: Sound,
    gain: f32,
    beats_per_bar: BeatsPerBar,
    count_in: CountIn,
    /// Whether it goes on clicking once the tracks play.
    while_playing: bool,
}

impl Metronome {
    /// Makes the clicks at `sample_rate`. They are played at `gain`, from 0.0 to 1.0,
    /// before the tracks start and while they play.
    ///
    /// This takes memory and some time, so it is not for the audio thread.
    #[must_use]
    pub fn new(
        sound: ClickSound,
        sample_rate: u32,
        gain: f32,
        beats_per_bar: BeatsPerBar,
        count_in: CountIn,
    ) -> Self {
        ClickCache::default().metronome(sound, sample_rate, gain, beats_per_bar, count_in)
    }

    /// The same metronome, but silent once the tracks play: it only counts in.
    #[must_use]
    pub fn count_in_only(self) -> Self {
        Self {
            while_playing: false,
            ..self
        }
    }

    /// Whether it clicks while the tracks play.
    pub(crate) const fn clicks_while_playing(&self) -> bool {
        self.while_playing
    }

    /// The bar used to accent each click.
    #[must_use]
    pub const fn beats_per_bar(&self) -> BeatsPerBar {
        self.beats_per_bar
    }

    /// How many beats are counted before the tracks start.
    pub(crate) fn beats_before(&self) -> u64 {
        u64::from(self.beats_per_bar.get()) * u64::from(self.count_in.bars())
    }

    /// The click of a beat, as the strength of a stroke: the first of a bar is the
    /// accent. `beat` is how far it is from beat 0 of the pattern, on either side.
    pub(crate) const fn step(&self, beat: u64) -> Step {
        if self.beats_per_bar.starts_at(beat) {
            Step::Accent
        } else {
            Step::Stroke
        }
    }

    /// The samples of the click that [`step`](Self::step) names.
    pub(crate) fn samples(&self, step: Step) -> &[f32] {
        match step {
            Step::Accent => &self.first,
            Step::Rest | Step::Ghost | Step::Stroke => &self.others,
        }
    }

    /// How loud the clicks are.
    pub(crate) const fn gain(&self) -> f32 {
        self.gain
    }

    /// Whether the clicks of both are the same to the ear, however loud.
    pub(crate) fn sounds_like(&self, other: &Self) -> bool {
        self.sound == other.sound
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::{Design, Flaw};
    use syzygy_engine::{Beats, Tempo, frame_at};

    #[test]
    fn the_first_beat_of_a_bar_is_higher_than_the_others() {
        for sound in ClickSound::ALL {
            let metronome = Metronome::new(sound, 48_000, 1.0, BeatsPerBar::FOUR, CountIn::OneBar);
            // How often the wave goes up through the middle in its first 20 ms.
            let waves = |beat| {
                let samples = metronome.samples(metronome.step(beat));
                let next = samples.iter().skip(1);
                let pairs = samples.iter().zip(next).take(960);
                pairs.filter(|(a, b)| **a <= 0.0 && **b > 0.0).count()
            };
            assert!(waves(0) > waves(1), "{sound:?}");
        }
    }

    #[test]
    fn every_click_is_a_sound_that_is_fit_for_the_app() {
        for bell in ClickSound::ALL.map(ClickSound::designs).as_flattened() {
            let design = Design::Bell(*bell);
            let flaw = Flaw::of(|rate| design.sounds(rate));
            // Only its accent is played, so how the other two compare does not matter.
            assert!(
                matches!(flaw, None | Some(Flaw::Dull)),
                "{design:?}: {flaw:?}"
            );
            assert_eq!(design.settled(), design);
        }
    }

    #[test]
    fn a_click_is_over_before_the_next_beat() -> Result<(), Box<dyn std::error::Error>> {
        for rate in [44_100, 48_000, 192_000] {
            let fastest = Tempo::new(400)?;
            let beat = frame_at(Beats::from_integer(1), fastest, rate).ok_or("no beat")?;
            for sound in ClickSound::ALL {
                let clicks = Metronome::new(sound, rate, 1.0, BeatsPerBar::FOUR, CountIn::Off);
                for samples in [&clicks.first, &clicks.others] {
                    assert!(u64::try_from(samples.len())? < beat, "{sound:?} at {rate}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn no_two_clicks_are_alike() {
        let designs = ClickSound::ALL.map(ClickSound::designs);
        let designs = designs.as_flattened();
        for (index, design) in designs.iter().enumerate() {
            assert!(!designs.iter().skip(index + 1).any(|other| other == design));
        }
        assert_eq!(
            ClickSound::ALL.map(ClickSound::name),
            ["Click", "Wood block", "Beep"]
        );
    }

    #[test]
    fn making_a_click_pair_only_needs_each_accent_and_its_work_buffer() {
        for sound in ClickSound::ALL {
            let mut frames = 0;
            let used = allocation_counter::measure(|| {
                let pair = Metronome::new(sound, 48_000, 1.0, BeatsPerBar::FOUR, CountIn::Off);
                frames = pair.first.len() + pair.others.len();
                std::hint::black_box(pair);
            });
            // Leave room for the tones and headers, less than another attack.
            let buffers = frames * size_of::<f32>();
            assert!(
                used.bytes_total < (2 * buffers + 2_048) as u64,
                "{sound:?} {used:?}"
            );
        }
    }

    #[test]
    fn every_name_is_the_sound_of_its_own_design_struck_hard() {
        for (sound, bell) in [
            (ClickSound::Click, CLICK),
            (ClickSound::WoodBlock, WOOD_BLOCK),
            (ClickSound::Beep, BEEP),
        ] {
            let designs = sound.designs();
            assert_eq!(designs.first(), Some(&bell));
            for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
                let clicks = Metronome::new(sound, rate, 1.0, BeatsPerBar::FOUR, CountIn::Off);
                for (design, samples) in designs.iter().zip([&clicks.first, &clicks.others]) {
                    assert_eq!(Design::Bell(*design).sounds(rate).of(Step::Accent), samples);
                }
            }
        }
    }

    #[test]
    fn a_count_in_is_as_long_as_its_name_says() {
        let counted = CountIn::ALL.map(|count_in| {
            let three = BeatsPerBar::new(3).unwrap_or_default();
            let clicks = Metronome::new(ClickSound::Beep, 8_000, 1.0, three, count_in);
            (count_in.name(), clicks.beats_before())
        });
        assert_eq!(counted, [("Off", 0), ("1 bar", 3), ("2 bars", 6)]);
    }
}
