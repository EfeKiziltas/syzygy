//! How the user has set the metronome.
//!
//! It belongs to the person and not to a pattern: it is kept with the
//! [`settings`](crate::settings) of the app, no pattern file or export has it, and Undo
//! does not know it.

use syzygy_audio::{ClickCache, ClickSound, CountIn, Metronome};
use syzygy_engine::BeatsPerBar;

use crate::volume::Volume;

/// What the controls of the metronome say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetronomeChoice {
    /// Whether it is switched on. The rest is remembered while it is off.
    pub on: bool,
    /// What a click sounds like.
    pub sound: ClickSound,
    /// How loud the clicks are.
    pub volume: Volume,
    /// The length of a bar, whose first beat has a click of its own.
    pub beats_per_bar: BeatsPerBar,
    /// How long it counts before the tracks start.
    pub count_in: CountIn,
    /// Whether it is to go on clicking once they play. What it does is what
    /// [`clicks_while_playing`](Self::clicks_while_playing) says.
    pub while_playing: bool,
}

impl MetronomeChoice {
    /// The metronome to play at `sample_rate`, or `None` while it is off.
    ///
    /// This makes its clicks, so it is not for the audio thread.
    #[must_use]
    pub fn to_play(&self, sample_rate: u32) -> Option<Metronome> {
        self.to_play_with(sample_rate, &mut ClickCache::default())
    }

    /// Like [`to_play`](Self::to_play), keeping the clicks for the next change of settings.
    #[must_use]
    pub fn to_play_with(&self, sample_rate: u32, clicks: &mut ClickCache) -> Option<Metronome> {
        let Self {
            on,
            sound,
            volume,
            beats_per_bar,
            count_in,
            while_playing: _,
        } = *self;
        on.then(|| {
            let gain = volume.gain();
            let metronome = clicks.metronome(sound, sample_rate, gain, beats_per_bar, count_in);
            if self.clicks_while_playing() {
                metronome
            } else {
                metronome.count_in_only()
            }
        })
    }

    /// Whether it has no choice but to click while the tracks play: without a count-in
    /// nothing else would be heard of it.
    #[must_use]
    pub const fn has_to_click(&self) -> bool {
        matches!(self.count_in, CountIn::Off)
    }

    /// Whether it clicks while the tracks play, if it is on.
    #[must_use]
    pub const fn clicks_while_playing(&self) -> bool {
        self.while_playing || self.has_to_click()
    }

    /// The bar that the user counts in: 4/4 while it is off.
    #[must_use]
    pub const fn bar(&self) -> BeatsPerBar {
        if self.on {
            self.beats_per_bar
        } else {
            BeatsPerBar::FOUR
        }
    }
}

/// Off, and set so that it is of use as soon as it is switched on.
impl Default for MetronomeChoice {
    fn default() -> Self {
        Self {
            on: false,
            sound: ClickSound::default(),
            volume: Volume::clamped(80),
            beats_per_bar: BeatsPerBar::default(),
            count_in: CountIn::default(),
            while_playing: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arrangement::{Snapshot, arrange};
    use crate::model::Model;
    use crate::sound_library::SoundLibrary;
    use std::f64::consts::TAU;
    use syzygy_audio::Mixer;

    /// Play the groove or the metronome in isolation.
    fn render(metronome: Option<Metronome>, model: &Model, rate: u32, frames: usize) -> Vec<f32> {
        let mut mixer = Mixer::new(rate, model.bpm);
        let library = &mut SoundLibrary::new();
        let arrangement = arrange(&Snapshot::of(model), library, rate).0;
        let _ = mixer.sequencer_mut().set_arrangement(arrangement);
        let _ = mixer.sequencer_mut().set_metronome(metronome);
        mixer.sequencer_mut().play();
        let mut out = vec![0.0; frames];
        mixer.render(&mut out);
        out
    }

    /// How much there is of `samples` in the third of an octave that starts at `hz`.
    fn in_band(samples: &[f32], hz: f64, rate: u32) -> f64 {
        (0_u8..=u8::MAX)
            .map(|bin| hz + 25.0 * f64::from(bin))
            .take_while(|bin| *bin < hz * 1.26)
            .map(|bin| {
                let (mut sine, mut cosine) = (0.0, 0.0);
                for (frame, sample) in (0_u32..).zip(samples) {
                    let turn = TAU * bin * f64::from(frame) / f64::from(rate);
                    sine += f64::from(*sample) * turn.sin();
                    cosine += f64::from(*sample) * turn.cos();
                }
                sine.powi(2) + cosine.powi(2)
            })
            .sum()
    }

    #[test]
    fn every_click_is_heard_through_the_starter_groove() -> Result<(), Box<dyn std::error::Error>> {
        let starter = Model::default();
        let mut empty = starter.clone();
        empty.rows.clear();
        for rate in [44_100, 48_000] {
            let frames_per_beat = usize::try_from(rate * 60 / u32::from(starter.bpm.bpm()))?;
            // Listen to the first 40 ms of each beat.
            let start = usize::try_from(rate / 25)?;
            // 7, 4, 8 and 3 sixteenths meet again after 42 beats.
            // Include the second cycle, with tails across the first downbeat.
            let groove = render(None, &starter, rate, 84 * frames_per_beat);
            for sound in ClickSound::ALL {
                let choice = MetronomeChoice {
                    on: true,
                    sound,
                    count_in: CountIn::Off,
                    ..MetronomeChoice::default()
                };
                // Either click can land on the loudest beat when the bar length changes.
                let clicks = render(choice.to_play(rate), &empty, rate, 2 * frames_per_beat);
                for (kind, click) in ["downbeat", "beat"]
                    .into_iter()
                    .zip(clicks.chunks(frames_per_beat))
                {
                    let click = click.get(..start).ok_or("no beat")?;
                    let (power, hz) = (0_u8..12)
                        .map(|third| 400.0 * 2.0_f64.powf(f64::from(third) / 3.0))
                        .map(|hz| (in_band(click, hz, rate), hz))
                        .max_by(|a, b| a.0.total_cmp(&b.0))
                        .ok_or("no band")?;
                    for (beat, drums) in groove.chunks(frames_per_beat).enumerate() {
                        let drums = drums.get(..start).ok_or("no beat")?;
                        let louder = power / in_band(drums, hz, rate);
                        // Four times the power is 6 dB.
                        assert!(
                            louder > 4.0,
                            "{sound:?} {kind} at {rate} Hz, beat {beat}: {louder:.1}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn while_it_is_off_nothing_is_played_and_a_bar_is_four_beats()
    -> Result<(), Box<dyn std::error::Error>> {
        let three = BeatsPerBar::new(3).ok_or("no bar of 3")?;
        let off = MetronomeChoice {
            beats_per_bar: three,
            ..MetronomeChoice::default()
        };
        assert!(!off.on && off.to_play(8_000).is_none());
        assert_eq!(off.bar(), BeatsPerBar::FOUR);
        let on = MetronomeChoice { on: true, ..off };
        assert_eq!(on.bar(), three);
        // The slider is at 80, and as loud as the one of a track there.
        let gain = Volume::clamped(80).gain();
        let expected = Metronome::new(ClickSound::Click, 8_000, gain, three, CountIn::OneBar);
        assert_eq!(on.to_play(8_000), Some(expected));
        Ok(())
    }

    #[test]
    fn it_only_counts_in_if_that_was_chosen_and_there_is_a_count_in() {
        for (while_playing, count_in, clicks) in [
            (true, CountIn::Off, true),
            (true, CountIn::OneBar, true),
            (false, CountIn::Off, true),
            (false, CountIn::OneBar, false),
            (false, CountIn::TwoBars, false),
        ] {
            let choice = MetronomeChoice {
                on: true,
                count_in,
                while_playing,
                ..MetronomeChoice::default()
            };
            assert_eq!(choice.clicks_while_playing(), clicks);
            assert_eq!(choice.has_to_click(), count_in == CountIn::Off);
            let bar = BeatsPerBar::FOUR;
            let gain = choice.volume.gain();
            let expected = Metronome::new(choice.sound, 8_000, gain, bar, count_in);
            let expected = if clicks {
                expected
            } else {
                expected.count_in_only()
            };
            assert_eq!(choice.to_play(8_000), Some(expected));
        }
    }
}
