use super::{Factory, Knob};
use crate::sound::SoundSet;
use crate::synth::recipe::{Motion, Recipe, Resonance, burst, mode, resonance};
use crate::synth::strike::strike;

/// How much higher than its lowest tone the other tones of a drum head are,
/// and how loud they are next to it. A head is round, so they do not fit
/// together like the tones of a string, which is why a drum has a thud
/// and not a clear note.
const HEAD: [(f64, f64); 6] = [
    (1.0, 1.0),
    (1.59, 0.7),
    (2.14, 0.5),
    (2.65, 0.4),
    (2.92, 0.3),
    (3.6, 0.25),
];

/// Resonant head and shell, relative to the head that is struck. Their
/// pitches stay put while the struck head relaxes.
const SHELL: [(f64, f64, f64); 8] = [
    (1.72, 0.86, 0.75),
    (1.81, 0.55, 0.72),
    (2.80, 0.47, 0.50),
    (3.89, 0.63, 0.68),
    (4.31, 0.49, 0.57),
    (5.61, 0.46, 0.22),
    (8.50, 0.51, 0.28),
    (12.3, 0.44, 0.21),
];

/// A drum, described by what one hears.
///
/// How far each knob goes is in [`Design::knobs`](super::Design::knobs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drum {
    /// Its lowest tone, in Hz. A kick is near 50, a snare near 190.
    pub pitch_hz: f64,
    /// How long the head rings, in seconds.
    pub seconds: f64,
    /// How far the pitch falls right after the hit.
    pub drop: f64,
    /// The tones above the lowest one: 0 is a pure boom, 1 rings like an open drum.
    pub overtones: f64,
    /// The beater or the stick landing.
    pub click: f64,
    /// The rattle of snare wires: 0 for a drum without them.
    pub wires: f64,
    /// How high the click, the wires and the overtones sound.
    pub brightness: f64,
    /// How full it is: more makes it denser at the same peak.
    pub punch: f64,
    /// How much the shell and resonant head answer the blow.
    pub body: f64,
    /// How loud it is next to the rest of the kit.
    pub level: f64,
}

impl Drum {
    /// A bass drum, to start from.
    pub const KICK: Self = Self {
        pitch_hz: 50.0,
        seconds: 0.6,
        drop: 0.45,
        overtones: 0.5,
        click: 0.3,
        wires: 0.0,
        brightness: 0.25,
        punch: 0.5,
        body: 0.0,
        level: 1.0,
    };
    /// A snare drum, to start from.
    pub const SNARE: Self = Self {
        pitch_hz: 190.0,
        seconds: 0.2,
        drop: 0.12,
        overtones: 0.9,
        click: 0.7,
        wires: 0.7,
        brightness: 0.55,
        punch: 0.6,
        body: 0.0,
        level: 1.0,
    };
    /// A tom, to start from.
    pub const TOM: Self = Self {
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
}

impl Factory for Drum {
    fn kind(&self) -> &'static str {
        "drum"
    }

    fn knobs(&mut self) -> Vec<Knob<'_>> {
        vec![
            Knob::pitch(25.0..=600.0, &mut self.pitch_hz),
            Knob::length(3.0, &mut self.seconds),
            Knob::share(
                "drop",
                "Pitch drop",
                "How far the pitch falls right after the hit",
                &mut self.drop,
            ),
            Knob::share(
                "overtones",
                "Overtones",
                "None is a pure boom, all of them an open drum",
                &mut self.overtones,
            ),
            Knob::share(
                "click",
                "Click",
                "The beater or the stick landing",
                &mut self.click,
            ),
            Knob::share(
                "wires",
                "Snare wires",
                "The rattle under a snare drum",
                &mut self.wires,
            ),
            Knob::share(
                "brightness",
                "Brightness",
                "How high all but the lowest tone sounds",
                &mut self.brightness,
            ),
            Knob::share("punch", "Punch", "How full it is", &mut self.punch),
            Knob::body("Bring out the shell and resonant head", &mut self.body),
            Knob::level(&mut self.level),
        ]
    }

    fn sounds(&self, sample_rate: u32) -> SoundSet {
        let hz = self.pitch_hz;
        let seconds = self.seconds;
        let overtones = self.overtones;
        let bright = self.brightness;
        let up = (3.0 * bright).exp2();
        let modes = HEAD.map(|(ratio, level)| {
            let level = if ratio > 1.0 {
                level * overtones
            } else {
                level
            };
            // The higher a tone, the sooner it is gone.
            mode(hz * ratio, level, seconds * ratio.powf(-1.3))
        });
        let body = self.body;
        let shell = SHELL.map(|(ratio, weight, length)| mode(hz * ratio, weight, seconds * length));
        let head = Resonance {
            modes: &modes,
            level: 1.0,
            motion: Motion::Glide {
                amount: self.drop * 1.5,
                seconds: seconds * 0.25,
            },
        };
        // The shell colours the contact more than the wires, which keep
        // rattling a little after the head.
        let beater = up * (-2.8 * body).exp2();
        let wire = up * (-body).exp2();
        let rattle = seconds * 1.2;
        strike(
            &Recipe {
                seconds: rattle,
                level: self.level,
                resonances: &[head, resonance(&shell, body * overtones, 0.0017)],
                shimmer: &[],
                bursts: &[
                    burst(
                        self.click,
                        (800.0 * beater, 3_200.0 * beater),
                        0.02 + 0.04 * body,
                        1.0,
                    ),
                    burst(self.wires, (600.0 * wire, 3_000.0 * wire), rattle, 0.7),
                ],
                edge_hz: 500.0 * (5.0 * bright).exp2(),
                drive: 1.0 + 2.0 * self.punch,
            },
            sample_rate,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::Design;
    use super::super::testing::{assert_unbroken, brightness, energy, tail};
    use super::*;
    use syzygy_engine::Step;

    #[test]
    fn each_knob_does_what_it_says() {
        let with = |change: fn(&mut Drum)| {
            let mut drum = Drum::TOM;
            change(&mut drum);
            Design::Drum(drum).sounds(48_000)
        };
        let plain = with(|_| ());
        assert!(brightness(&with(|d| d.pitch_hz = 200.0)) > brightness(&plain));
        assert!(with(|d| d.seconds = 1.5).frames() > plain.frames());
        assert!(brightness(&with(|d| d.drop = 1.0)) > brightness(&plain));
        assert!(brightness(&with(|d| d.overtones = 0.0)) < brightness(&plain));
        assert!(brightness(&with(|d| d.click = 1.0)) > brightness(&plain));
        assert!(brightness(&with(|d| d.wires = 1.0)) > brightness(&plain));
        assert!(brightness(&with(|d| d.brightness = 1.0)) > brightness(&plain));
        let energy_of = |sounds: &SoundSet| energy(sounds.of(Step::Accent));
        assert!(energy_of(&with(|d| d.punch = 1.0)) > energy_of(&plain));
        assert!(energy_of(&with(|d| d.level = 0.5)) < energy_of(&plain));
        assert!(tail(&with(|d| d.seconds = 0.1), 4_800) < tail(&plain, 4_800));
    }

    #[test]
    fn no_setting_of_the_knobs_breaks_the_sound() {
        for end in [-5.0, 0.0, 1.0, 5_000.0] {
            assert_unbroken(Design::Drum(Drum {
                pitch_hz: end,
                seconds: end,
                drop: end,
                overtones: end,
                click: end,
                wires: end,
                brightness: end,
                punch: end,
                body: end,
                level: end,
            }));
        }
    }
}
