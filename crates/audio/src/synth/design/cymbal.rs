use super::{Factory, Knob};
use crate::sound::SoundSet;
use crate::synth::recipe::{Motion, Recipe, Resonance, Shimmer, burst, mode, resonance};
use crate::synth::strike::strike;

/// The stick and first contact with the metal, in Hz, relative level and
/// seconds. A longer cymbal wash should not lengthen the stick sound.
const TIP: [(f64, f64, f64); 8] = [
    (242.0, 1.15, 0.058),
    (637.0, 0.52, 0.064),
    (3_871.0, 0.81, 0.094),
    (3_932.0, 0.66, 0.077),
    (4_810.0, 0.73, 0.11),
    (4_862.0, 0.65, 0.13),
    (6_570.0, 0.9, 0.03),
    (6_901.0, 0.99, 0.043),
];

/// Bow resonances in Hz, relative strength and share of the decay time.
/// Close pairs beat against each other. The lower tones outlast the ping.
const BOW: [(f64, f64, f64); 16] = [
    (353.0, 0.19, 0.51),
    (623.0, 0.15, 0.25),
    (1_221.0, 0.08, 0.51),
    (1_590.0, 0.12, 1.04),
    (1_624.0, 0.19, 1.12),
    (2_011.0, 0.08, 0.93),
    (2_108.0, 0.14, 0.83),
    (2_651.0, 0.15, 0.98),
    (2_694.0, 0.21, 0.92),
    (3_277.0, 0.19, 0.69),
    (3_866.0, 0.23, 0.54),
    (3_912.0, 0.25, 0.49),
    (3_965.0, 0.26, 0.44),
    (4_823.0, 0.36, 0.33),
    (4_917.0, 0.38, 0.32),
    (5_913.0, 0.29, 0.26),
];

/// The bow bends at impact. A slight rise in pitch that settles over
/// half a second keeps its strongest tones from locking to the beat.
const fn flex(rise_seconds: f64) -> Motion {
    Motion::Glide {
        amount: 0.007,
        seconds: 3.45, // 60 dB down after 6.9 time constants.
        rise_seconds,
    }
}

/// The softer ring between the distinct pitches of the bow. It builds
/// after the strike, and the highest tones die away first.
pub(super) fn bow_wash(level: f64, up: f64, seconds: f64) -> Shimmer {
    Shimmer {
        level,
        count: 32,
        low_hz: 1_240.0 * up,
        high_hz: 6_700.0 * up,
        low_seconds: seconds * 1.72,
        high_seconds: seconds * 0.52,
        motion: flex(0.013),
    }
}

/// A cymbal, described by what one hears.
///
/// `stick`, `ping`, `wash`, `ring` and the bow are mixed together.
/// How far each knob goes is in
/// [`Design::knobs`](super::Design::knobs).
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Cymbal {
    /// How long it rings, in seconds.
    pub seconds: f64,
    /// How high it sounds: 0 is dark, 1 is crisp.
    pub brightness: f64,
    /// The stick landing, from a tick to a woody tap as the body comes forward.
    pub stick: f64,
    /// The "ting" right after it: high tones that are gone at once.
    pub ping: f64,
    /// The hiss that lingers behind the stick and the ringing metal.
    pub wash: f64,
    /// Tones that keep ringing. A little gives it a pitch; much of it sounds
    /// metallic.
    pub ring: f64,
    /// The strength of the bow and the warmth it gives the stick and wash.
    pub body: f64,
    /// How loud it is next to the rest of the kit.
    pub level: f64,
}

impl Factory for Cymbal {
    fn kind(&self) -> &'static str {
        "cymbal"
    }

    fn knobs(&mut self) -> Vec<Knob<'_>> {
        vec![
            Knob::length(6.0, &mut self.seconds),
            Knob::share(
                "brightness",
                "Brightness",
                "None is dark, all of it is crisp",
                &mut self.brightness,
            ),
            Knob::share(
                "stick",
                "Stick",
                "The sound of the stick landing",
                &mut self.stick,
            ),
            Knob::share("ping", "Ping", "The ting right after it", &mut self.ping),
            Knob::share("wash", "Wash", "The hiss that stays", &mut self.wash),
            Knob::share(
                "ring",
                "Ring",
                "Tones that keep ringing: much of it sounds metallic",
                &mut self.ring,
            ),
            Knob::body(
                "Bring out the bow of the cymbal and warm the wash",
                &mut self.body,
            ),
            Knob::level(&mut self.level),
        ]
    }

    fn sounds(&self, sample_rate: u32) -> SoundSet {
        let (stick, ping, wash) = (self.stick, self.ping, self.wash);
        let seconds = self.seconds;
        // From three quarters of an octave down to as much up.
        let up = (1.5 * (self.brightness - 0.5)).exp2();
        let body = self.body;
        let tip = TIP.map(|(hz, level, length)| mode(hz * up, level, length));
        let bow = BOW.map(|(hz, level, length)| mode(hz * up, level, seconds * length));
        // As the bow comes forward the stick has more wood and the wash
        // darkens. Shift the noise bands down by octaves.
        let band = |low: f64, high: f64, octaves: f64| {
            let shift = up * (-octaves * body).exp2();
            (low * shift, (high * shift).min(14_000.0))
        };

        let ping_tones = Shimmer {
            level: ping,
            count: 300,
            low_hz: 3_200.0 * up,
            high_hz: 9_000.0 * up,
            low_seconds: 0.35,
            high_seconds: 0.25,
            motion: Motion::Rise(0.001),
        };
        let ring_tones = Shimmer {
            level: self.ring,
            count: 500,
            low_hz: 900.0 * up,
            high_hz: 10_000.0 * up,
            low_seconds: seconds,
            high_seconds: seconds * 0.6,
            motion: Motion::Rise(0.003),
        };
        strike(
            &Recipe {
                seconds,
                level: self.level,
                resonances: &[
                    resonance(&tip, 0.98 * body * stick, 0.009),
                    Resonance {
                        modes: &bow,
                        level: 0.33 * body,
                        motion: flex(0.0011),
                    },
                ],
                shimmer: &[ping_tones, ring_tones, bow_wash(body * 0.23, up, seconds)],
                bursts: &[
                    burst(
                        stick,
                        band(4_000.0, 13_000.0, 1.24),
                        0.05 - 0.037 * body,
                        0.8 - 0.3 * body,
                    ),
                    burst(
                        stick * (0.4 - 0.15 * body),
                        band(3_500.0, 11_000.0, 0.87),
                        0.3 - 0.23 * body,
                        -0.3 + 0.82 * body,
                    ),
                    burst(
                        wash,
                        band(5_000.0, 14_000.0, 1.71),
                        seconds * (0.7 + 0.04 * body),
                        0.3,
                    )
                    .rising(0.009 * body),
                    burst(
                        wash * (0.3 + 0.45 * body),
                        band(2_000.0, 6_000.0, 1.4),
                        seconds * (0.5 + 0.54 * body),
                        -0.6 * (1.0 - body),
                    )
                    .rising(0.019 * body),
                ],
                edge_hz: 14_000.0 * up,
                reflections: 0.13 * body,
                drive: 1.2,
            },
            sample_rate,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::Design;
    use super::super::testing::{CYMBAL, assert_unbroken, brightness, energy, tail};
    use super::*;
    use syzygy_engine::Step;

    #[test]
    fn each_knob_does_what_it_says() {
        let with = |change: fn(&mut Cymbal)| {
            let mut cymbal = Cymbal {
                seconds: 0.6,
                ..CYMBAL
            };
            change(&mut cymbal);
            Design::Cymbal(cymbal).sounds(48_000)
        };
        let plain = with(|_| ());
        // What is left after a quarter of a second.
        let late = |sounds: &SoundSet| tail(sounds, 12_000);
        assert!(brightness(&with(|c| c.brightness = 0.9)) > brightness(&plain));
        assert!(brightness(&with(|c| c.brightness = 0.1)) < brightness(&plain));
        assert!(with(|c| c.seconds = 1.0).frames() > plain.frames());
        assert!(late(&with(|c| c.stick = 0.1)) > late(&plain));
        assert!(late(&with(|c| c.ping = 1.0)) < late(&plain));
        assert!(late(&with(|c| c.wash = 1.0)) > late(&plain));
        assert!(late(&with(|c| c.ring = 1.0)) > late(&plain));
        let energy_of = |sounds: &SoundSet| energy(sounds.of(Step::Accent));
        assert!(energy_of(&with(|c| c.level = 0.4)) < energy_of(&plain));
    }

    /// How often the accent goes through zero, as the frequency that does so in Hz.
    fn middle_hz(sounds: &SoundSet) -> f64 {
        let accent = sounds.of(Step::Accent);
        let after = accent.iter().skip(1);
        let through = accent.iter().zip(after).filter(|(a, b)| *a * *b < 0.0);
        let length = u32::try_from(accent.len()).unwrap_or(u32::MAX);
        f64::from(u32::try_from(through.count()).unwrap_or(0)) * 24_000.0 / f64::from(length)
    }

    #[test]
    fn the_tones_lie_where_the_brightness_puts_them() {
        let only = |change: fn(&mut Cymbal)| {
            let mut cymbal = Cymbal {
                seconds: 0.3,
                brightness: 0.5,
                stick: 0.0,
                ping: 0.0,
                wash: 0.0,
                ring: 0.0,
                body: 0.0,
                level: 0.8,
            };
            change(&mut cymbal);
            middle_hz(&Design::Cymbal(cymbal).sounds(48_000))
        };
        // The ping lies between 3,200 and 9,000 Hz, its lower tones the loudest.
        let ping = only(|c| c.ping = 1.0);
        assert!((4_700.0..5_200.0).contains(&ping), "{ping}");
        let bright = only(|c| (c.ping, c.brightness) = (1.0, 1.0));
        assert!((7_000.0..10_000.0).contains(&bright), "{bright}");
        let [dark, wash, bright] = [
            only(|c| (c.wash, c.brightness) = (1.0, 0.0)),
            only(|c| c.wash = 1.0),
            only(|c| (c.wash, c.brightness) = (1.0, 1.0)),
        ];
        assert!(dark < wash && wash < bright, "{dark} {wash} {bright}");
    }

    #[test]
    fn no_setting_of_the_knobs_breaks_the_sound() {
        for end in [-5.0, 0.0, 1.0, 50.0] {
            assert_unbroken(Design::Cymbal(Cymbal {
                seconds: end,
                brightness: end,
                stick: end,
                ping: end,
                wash: end,
                ring: end,
                body: end,
                level: end,
            }));
        }
    }
}
