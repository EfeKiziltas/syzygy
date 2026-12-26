use super::{Factory, Knob};
use crate::sound::SoundSet;
use crate::synth::recipe::{Recipe, Shimmer, burst, mode, resonance};
use crate::synth::strike::strike;

/// Bow resonances in Hz, relative strength and share of the decay time.
/// Close pairs beat against each other. The lower tones outlast the ping.
const BOW: [(f64, f64, f64); 16] = [
    (342.0, 0.28, 0.07),
    (435.0, 0.32, 0.11),
    (580.0, 0.18, 0.06),
    (923.0, 0.11, 0.08),
    (1_616.0, 0.09, 0.98),
    (1_653.0, 0.06, 0.96),
    (2_127.0, 0.10, 0.85),
    (2_177.0, 0.10, 0.94),
    (2_654.0, 0.23, 0.86),
    (2_660.0, 0.12, 0.89),
    (2_752.0, 0.19, 0.90),
    (2_785.0, 0.09, 0.73),
    (3_877.0, 0.13, 0.68),
    (3_916.0, 0.17, 0.54),
    (4_772.0, 0.34, 0.40),
    (4_864.0, 0.40, 0.36),
];

/// The softer ring between the distinct pitches of the bow. It builds
/// after the strike, and the highest tones die away first.
pub(super) fn bow_wash(level: f64, up: f64, seconds: f64) -> Shimmer {
    Shimmer {
        level,
        count: 24,
        low_hz: 1_550.0 * up,
        high_hz: 6_620.0 * up,
        low_seconds: seconds * 1.12,
        high_seconds: seconds * 0.68,
        rise_seconds: 0.013,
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
    /// The stick landing: a short, noisy tick.
    pub stick: f64,
    /// The "ting" right after it: high tones that are gone at once.
    pub ping: f64,
    /// The hiss that stays: noise, so it never sounds like metal.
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
                "The stick landing: a noisy tick",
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
            rise_seconds: 0.001,
        };
        let ring_tones = Shimmer {
            level: self.ring,
            count: 500,
            low_hz: 900.0 * up,
            high_hz: 10_000.0 * up,
            low_seconds: seconds,
            high_seconds: seconds * 0.6,
            rise_seconds: 0.003,
        };
        strike(
            &Recipe {
                seconds,
                level: self.level,
                resonances: &[resonance(&bow, 0.37 * body, 0.0008)],
                shimmer: &[ping_tones, ring_tones, bow_wash(body * 0.3, up, seconds)],
                bursts: &[
                    burst(
                        stick,
                        band(4_000.0, 13_000.0, 1.3),
                        0.05 - 0.032 * body,
                        0.8 - 0.3 * body,
                    ),
                    burst(
                        stick * (0.4 - 0.15 * body),
                        band(3_500.0, 11_000.0, 0.84),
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
                reflections: 0.0,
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
