use super::{Factory, Knob, cymbal::bow_wash};
use crate::sound::SoundSet;
use crate::synth::recipe::{Recipe, burst, mode, resonance};
use crate::synth::strike::strike;

/// How much higher than the lowest tone the others are: for the round cup of
/// a cymbal, for a folded cowbell, and how loud each is.
const TONES: [(f64, f64, f64); 7] = [
    (1.0, 1.0, 1.0),
    (1.71, 1.49, 0.9),
    (2.59, 2.48, 0.6),
    (3.58, 3.33, 0.55),
    (4.8, 4.47, 0.45),
    (6.32, 5.85, 0.35),
    (8.37, 7.44, 0.25),
];

/// Sympathetic vibration of the cymbal around the cup or the two sides
/// of a cowbell. Each entry gives pitch ratio, weight and decay for both.
const BODY: [([f64; 3], [f64; 3]); 8] = [
    ([2.42, 0.51, 0.93], [1.05, 0.48, 0.65]),
    ([2.93, 0.44, 0.77], [1.54, 0.82, 0.59]),
    ([4.47, 0.72, 0.68], [2.42, 0.31, 0.52]),
    ([4.55, 0.76, 0.53], [3.86, 0.42, 0.45]),
    ([5.72, 0.92, 0.50], [4.82, 0.81, 0.45]),
    ([6.96, 0.68, 0.44], [6.06, 0.87, 0.39]),
    ([7.20, 0.85, 0.39], [6.21, 0.66, 0.36]),
    ([9.26, 0.57, 0.29], [7.20, 0.39, 0.27]),
];

/// A bell, described by what one hears.
///
/// How far each knob goes is in [`Design::knobs`](super::Design::knobs).
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Bell {
    /// Its lowest tone, in Hz.
    pub pitch_hz: f64,
    /// How long it rings, in seconds.
    pub seconds: f64,
    /// 0 rings like a cup, 1 clanks like a cowbell.
    pub clank: f64,
    /// The tones above the lowest one: 0 is a pure tone.
    pub overtones: f64,
    /// The stick landing.
    pub stick: f64,
    /// How high it sounds.
    pub brightness: f64,
    /// How much the rest of the cymbal or the sides of the cowbell ring along.
    pub body: f64,
    /// How loud it is next to the rest of the kit.
    pub level: f64,
}

impl Factory for Bell {
    fn kind(&self) -> &'static str {
        "bell"
    }

    fn knobs(&mut self) -> Vec<Knob<'_>> {
        vec![
            Knob::pitch(100.0..=3_000.0, &mut self.pitch_hz),
            Knob::length(4.0, &mut self.seconds),
            Knob::share(
                "clank",
                "Clank",
                "None rings like a cup, all of it clanks like a cowbell",
                &mut self.clank,
            ),
            Knob::share(
                "overtones",
                "Overtones",
                "The tones above the lowest one",
                &mut self.overtones,
            ),
            Knob::share("stick", "Stick", "The stick landing", &mut self.stick),
            Knob::share(
                "brightness",
                "Brightness",
                "How high it sounds",
                &mut self.brightness,
            ),
            Knob::body(
                "Bring out the surrounding cymbal or the sides of the cowbell",
                &mut self.body,
            ),
            Knob::level(&mut self.level),
        ]
    }

    fn sounds(&self, sample_rate: u32) -> SoundSet {
        let hz = self.pitch_hz;
        let seconds = self.seconds;
        let clank = self.clank;
        let bright = self.brightness;
        let blend = |cup: f64, cowbell: f64| cup + (cowbell - cup) * clank;
        let modes = TONES.map(|(cup, cowbell, level)| {
            let ratio = blend(cup, cowbell);
            let level = if ratio > 1.0 {
                level * self.overtones
            } else {
                level
            };
            mode(hz * ratio, level, seconds * ratio.powf(-0.8))
        });
        let side = BODY.map(
            |([cup_pitch, cup_level, cup_length], [side_pitch, side_level, side_length])| {
                mode(
                    hz * blend(cup_pitch, side_pitch),
                    blend(cup_level, side_level),
                    seconds * blend(cup_length, side_length),
                )
            },
        );
        let body = self.body;
        let ringing = body * self.overtones;
        let up = (2.0 * (bright - 0.5) - 0.65 * body).exp2();
        strike(
            &Recipe {
                seconds,
                level: self.level,
                resonances: &[
                    resonance(&modes, 1.0, 0.0),
                    resonance(&side, ringing * blend(2.84, 1.63), 0.0007),
                ],
                // Striking the cup also excites the rest of the cymbal.
                shimmer: &[bow_wash(ringing * (1.0 - clank) * 1.4, hz / 660.0, seconds)],
                bursts: &[
                    burst(
                        self.stick * (1.0 + 0.55 * body),
                        (2_000.0 * up, 9_000.0 * up),
                        0.01 + 0.045 * body,
                        0.9,
                    ),
                    burst(
                        ringing * blend(0.95, 0.25),
                        (1_800.0, 6_800.0),
                        seconds * 0.65,
                        0.62,
                    )
                    .rising(0.01),
                ],
                edge_hz: 1_500.0 * (3.0 * bright).exp2(),
                reflections: 0.0,
                drive: 1.0,
            },
            sample_rate,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::Design;
    use super::super::testing::{BELL, assert_unbroken, brightness, energy};
    use super::*;
    use syzygy_engine::Step;

    #[test]
    fn each_knob_does_what_it_says() {
        let with = |change: fn(&mut Bell)| {
            let mut bell = Bell {
                seconds: 0.5,
                ..BELL
            };
            change(&mut bell);
            Design::Bell(bell).sounds(48_000)
        };
        let plain = with(|_| ());
        assert!(brightness(&with(|b| b.pitch_hz = 900.0)) > brightness(&plain));
        assert!(with(|b| b.seconds = 1.0).frames() > plain.frames());
        // The tones of a cowbell are closer together, so they are lower.
        assert!(brightness(&with(|b| b.clank = 1.0)) < brightness(&plain));
        assert!(brightness(&with(|b| b.overtones = 0.0)) < brightness(&plain));
        assert!(brightness(&with(|b| b.stick = 1.0)) > brightness(&plain));
        assert!(brightness(&with(|b| b.brightness = 1.0)) > brightness(&plain));
        let energy_of = |sounds: &SoundSet| energy(sounds.of(Step::Accent));
        assert!(energy_of(&with(|b| b.level = 0.4)) < energy_of(&plain));
    }

    #[test]
    fn a_bell_keeps_its_pitch() {
        let pure = Design::Bell(Bell {
            pitch_hz: 1_000.0,
            seconds: 0.5,
            overtones: 0.0,
            stick: 0.0,
            ..BELL
        });
        let sounds = pure.sounds(48_000);
        // Half a turn is 24 samples, and it is no shorter right after the hit.
        let below = |sample: &f32| *sample < 0.0;
        let half = sounds.of(Step::Accent).iter().position(below);
        assert!(half.is_some_and(|half| half.abs_diff(24) <= 1), "{half:?}");
    }

    #[test]
    fn no_setting_of_the_knobs_breaks_the_sound() {
        for end in [-5.0, 0.0, 1.0, 5_000.0] {
            assert_unbroken(Design::Bell(Bell {
                pitch_hz: end,
                seconds: end,
                clank: end,
                overtones: end,
                stick: end,
                brightness: end,
                body: end,
                level: end,
            }));
        }
    }
}
