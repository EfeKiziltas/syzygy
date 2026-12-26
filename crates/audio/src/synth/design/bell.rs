use super::{Factory, Knob};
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
    ([1.02, 0.37, 0.45], [1.03, 0.47, 0.49]),
    ([2.78, 0.44, 0.76], [1.55, 0.76, 0.62]),
    ([3.57, 0.82, 0.59], [2.18, 0.52, 0.52]),
    ([4.81, 0.78, 0.46], [3.73, 0.41, 0.43]),
    ([4.87, 0.74, 0.50], [4.96, 0.81, 0.38]),
    ([6.88, 0.41, 0.26], [5.40, 0.73, 0.37]),
    ([7.13, 0.46, 0.34], [6.27, 0.64, 0.34]),
    ([9.40, 0.61, 0.17], [7.20, 0.43, 0.28]),
];

/// A bell, described by what one hears.
///
/// How far each knob goes is in [`Design::knobs`](super::Design::knobs).
#[derive(Debug, Clone, Copy, PartialEq)]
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

impl Bell {
    /// A cowbell, to start from.
    pub const COWBELL: Self = Self {
        pitch_hz: 562.0,
        seconds: 0.35,
        clank: 1.0,
        overtones: 0.8,
        stick: 0.35,
        brightness: 0.5,
        body: 0.0,
        level: 0.7,
    };
    /// The bell of a ride cymbal, to start from.
    pub const RIDE_BELL: Self = Self {
        pitch_hz: 612.0,
        seconds: 1.5,
        clank: 0.0,
        overtones: 1.0,
        stick: 0.3,
        brightness: 0.45,
        body: 0.0,
        level: 0.75,
    };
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
            |([cup_hz, cup_level, cup_length], [side_hz, side_level, side_length])| {
                mode(
                    hz * blend(cup_hz, side_hz),
                    blend(cup_level, side_level),
                    seconds * blend(cup_length, side_length),
                )
            },
        );
        let body = self.body;
        let ringing = body * self.overtones;
        let up = (2.0 * (bright - 0.5) - body).exp2();
        strike(
            &Recipe {
                seconds,
                level: self.level,
                resonances: &[
                    resonance(&modes, 1.0, 0.0),
                    resonance(&side, ringing * blend(3.2, 1.1), 0.0007),
                ],
                shimmer: &[],
                bursts: &[
                    burst(
                        self.stick,
                        (2_000.0 * up, 9_000.0 * up),
                        0.01 + 0.045 * body,
                        0.9,
                    ),
                    burst(
                        0.45 * ringing * (1.0 - clank),
                        (1_800.0, 6_800.0),
                        seconds * 0.78,
                        0.73,
                    ),
                ],
                edge_hz: 1_500.0 * (3.0 * bright).exp2(),
                drive: 1.0,
            },
            sample_rate,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::Design;
    use super::super::testing::{assert_unbroken, brightness, energy};
    use super::*;
    use syzygy_engine::Step;

    #[test]
    fn each_knob_does_what_it_says() {
        let with = |change: fn(&mut Bell)| {
            let mut bell = Bell {
                seconds: 0.5,
                ..Bell::RIDE_BELL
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
            ..Bell::RIDE_BELL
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
