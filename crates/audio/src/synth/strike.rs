//! Turns a [`Recipe`] into sound, the way a drum does: a blow sets tones
//! ringing, each of which dies away at its own speed, and makes some noise.
//!
//! This runs when a sound is chosen, never on the audio thread, so it may
//! allocate. A cymbal has a few hundred tones that ring for seconds, so the
//! tones are worked out eight at a time (see [`Ringing`]).

use std::f64::consts::TAU;
use std::sync::Arc;

use super::recipe::{Burst, Recipe, Shimmer};
use super::{Noise, PEAK};
use crate::sound::{Sound, SoundSet};

/// How hard a ghost stroke, a stroke and an accent hit, and where the noise of
/// each starts. This shapes their tone; how loud they are played is up to
/// the sequencer.
const HITS: [(f64, u32); 3] = [(0.4, 0x9E37_79B9), (0.7, 0x85EB_CA6B), (1.0, 0x27D4_EB2F)];

/// Where the random numbers that place the tones of a cymbal start. The same
/// for every hit: it is always the same cymbal.
const CYMBAL_SEED: u32 = 0xC2B2_AE35;

/// How many tones are worked out together, which the compiler turns into SIMD.
const LANES: usize = 8;
/// How many samples pass before a gliding pitch is worked out again.
const BLOCK: usize = 32;
/// A group of tones is given up once all of them are weaker than this.
const INAUDIBLE: f32 = 1e-5;
/// The end of a sound is faded over this long, so it does not click.
const FADE_SECONDS: f64 = 0.01;

/// The sounds of a ghost stroke, a stroke and an accent on the same instrument.
pub(super) fn strike(recipe: &Recipe<'_>, sample_rate: u32) -> SoundSet {
    let rate = f64::from(sample_rate.max(1));
    let mut part = vec![0.0; frames(recipe.seconds, rate)];
    let [ghost, stroke, accent] =
        HITS.map(|(hardness, seed)| hit(recipe, hardness, seed, rate, &mut part));
    SoundSet::new(ghost, stroke, accent)
}

/// One hit. Every strength has the same peak, so that how loud a stroke is
/// depends only on its gain.
fn hit(recipe: &Recipe<'_>, hardness: f64, seed: u32, rate: f64, part: &mut [f32]) -> Sound {
    // Mix straight into the shared sound. Only this hit owns it until it is ready.
    let mut sound: Sound = std::iter::repeat_n(0.0, part.len()).collect();
    let mix = Arc::make_mut(&mut sound);
    let edge = recipe.edge_hz * hardness;
    let glide = recipe.glide.amount * hardness;

    let modes = recipe.modes.iter().map(|mode| Tone {
        hz: mode.hz,
        level: mode.level * softened(mode.hz, edge),
        seconds: mode.seconds,
    });
    let still = Motion {
        glide,
        glide_seconds: recipe.glide.seconds,
        rise_seconds: 0.0,
    };
    if !recipe.modes.is_empty() {
        add_part(mix, part, 1.0, |part| ring(part, modes, still, rate));
    }

    // A knob at its lowest leaves a shimmer silent, and working out hundreds of
    // tones that nobody hears is most of the work.
    for shimmer in recipe.shimmer.iter().filter(|part| part.level > 0.0) {
        let motion = Motion {
            glide: 0.0,
            rise_seconds: shimmer.rise_seconds,
            ..still
        };
        add_part(mix, part, shimmer.level, |part| {
            ring(part, tones(shimmer, edge), motion, rate);
        });
    }

    let mut noise = Noise(seed);
    for burst in recipe.bursts {
        let level = burst.level * hardness.powf(burst.bite);
        add_part(mix, part, level, |part| {
            rattle(part, burst, hardness, &mut noise, rate);
        });
    }
    finish(mix, recipe.drive * hardness, rate);
    scale_to(mix, PEAK * single(recipe.level));
    sound
}

/// How much of a tone is left when tones above `edge` are muted.
fn softened(hz: f64, edge: f64) -> f64 {
    1.0 / (1.0 + (hz / edge).powi(2))
}

/// Lets `play` fill an empty buffer and adds that to `mix`, with its peak at `level`.
fn add_part(mix: &mut [f32], part: &mut [f32], level: f64, play: impl FnOnce(&mut [f32])) {
    part.fill(0.0);
    play(part);
    scale_to(part, single(level));
    for (sum, sample) in mix.iter_mut().zip(part) {
        *sum += *sample;
    }
}

/// Scales `sound` so that its loudest sample is `peak`; silence stays silent.
fn scale_to(sound: &mut [f32], peak: f32) {
    let loudest = sound
        .iter()
        .fold(0.0_f32, |loudest, sample| loudest.max(sample.abs()));
    if loudest > 0.0 {
        let scale = peak / loudest;
        for sample in sound {
            *sample *= scale;
        }
    }
}

/// Rounds off the peaks by `drive` and fades the very end.
fn finish(mix: &mut [f32], drive: f64, rate: f64) {
    scale_to(mix, single(drive));
    for sample in mix.iter_mut() {
        *sample = sample.tanh();
    }
    let fade = frames(FADE_SECONDS, rate).min(mix.len());
    let step = single(1.0 / count(fade));
    let mut left = 0.0;
    for sample in mix.iter_mut().rev().take(fade) {
        *sample *= left;
        left += step;
    }
}

/// One tone: a sine that dies away.
#[derive(Clone, Copy)]
struct Tone {
    hz: f64,
    level: f64,
    seconds: f64,
}

/// What a group of tones does over time besides dying away.
#[derive(Clone, Copy)]
struct Motion {
    /// How far above its pitch it starts, and how fast it comes down.
    glide: f64,
    glide_seconds: f64,
    /// How long it takes to build up.
    rise_seconds: f64,
}

/// The tones of a cymbal: evenly spread, each moved a little at random, with
/// random levels.
fn tones(shimmer: &Shimmer, edge: f64) -> impl Iterator<Item = Tone> {
    let mut noise = Noise(CYMBAL_SEED);
    let mut random = move || f64::midpoint(noise.next(), 1.0);
    let Shimmer {
        count,
        low_hz,
        high_hz,
        low_seconds,
        high_seconds,
        ..
    } = *shimmer;
    let octaves = (high_hz / low_hz).ln();
    (0..count).map(move |index| {
        let place = (f64::from(index) + random()) / f64::from(count);
        let hz = low_hz + (high_hz - low_hz) * place;
        let height = (hz / low_hz).ln() / octaves;
        Tone {
            hz,
            level: (0.2 + random()) * softened(hz, edge),
            seconds: low_seconds * (high_seconds / low_seconds).powf(height),
        }
    })
}

/// Eight tones, each a point that turns around zero and spirals into it. How
/// high the point is, is the sound. Turning a point takes a few
/// multiplications, where a sine would have to be worked out for every sample.
///
/// Each number has a list of its own, and the sum is taken last: that is what
/// lets the compiler do all eight at once.
#[derive(Default)]
struct Ringing {
    across: [f32; LANES],
    height: [f32; LANES],
    /// How a point moves in one sample: the cosine and the sine of its turn,
    /// both shrunk by its decay.
    cos: [f32; LANES],
    sin: [f32; LANES],
}

impl Ringing {
    /// Sets how fast the points turn, with every pitch multiplied by `pitch`.
    fn tune(&mut self, tones: &[Tone], pitch: f64, rate: f64) {
        let turns = self.cos.iter_mut().zip(&mut self.sin);
        for ((turn_cos, turn_sin), tone) in turns.zip(tones) {
            let shrink = decay(tone.seconds, rate);
            let (sin, cos) = (TAU * tone.hz * pitch / rate).sin_cos();
            *turn_cos = single(shrink * cos);
            *turn_sin = single(shrink * sin);
        }
    }

    /// The next sample of all the tones together.
    fn next(&mut self) -> f32 {
        let points = self.across.iter_mut().zip(&mut self.height);
        let turns = self.cos.iter().zip(&self.sin);
        for ((across, height), (cos, sin)) in points.zip(turns) {
            let moved = *across * cos - *height * sin;
            *height = *across * sin + *height * cos;
            *across = moved;
        }
        self.height.iter().fold(0.0, |sum, height| sum + height)
    }

    fn is_inaudible(&self) -> bool {
        let points = self.across.iter().chain(&self.height);
        points.into_iter().all(|side| side.abs() < INAUDIBLE)
    }
}

/// Adds tones to `out`. Those too high for the sample rate are left out.
fn ring(out: &mut [f32], tones: impl Iterator<Item = Tone>, motion: Motion, rate: f64) {
    let highest = rate * 0.45 / (1.0 + motion.glide);
    let tones: Vec<Tone> = tones.filter(|tone| tone.hz < highest).collect();
    for tones in tones.chunks(LANES) {
        let mut ringing = Ringing::default();
        for (across, tone) in ringing.across.iter_mut().zip(tones) {
            *across = single(tone.level);
        }
        ringing.tune(tones, 1.0, rate);
        let mut above = motion.glide;
        let settle = decay(motion.glide_seconds, rate / count(BLOCK));
        let mut missing: f32 = if motion.rise_seconds > 0.0 { 1.0 } else { 0.0 };
        let rise = single((-1.0 / (motion.rise_seconds.max(1e-9) * rate)).exp());
        for block in out.chunks_mut(BLOCK) {
            if above > 1e-4 {
                ringing.tune(tones, 1.0 + above, rate);
                above *= settle;
            }
            // A subnormal fraction is far too small to affect 1 - missing.
            // Repeatedly multiplying it can cost more than ringing the tones.
            if missing.is_subnormal() {
                missing = 0.0;
            }
            for sample in block {
                *sample += ringing.next() * (1.0 - missing);
                missing *= rise;
            }
            if ringing.is_inaudible() {
                break;
            }
        }
    }
}

/// Adds a burst of noise to `out`; a softer hit makes a duller one.
fn rattle(out: &mut [f32], burst: &Burst, hardness: f64, noise: &mut Noise, rate: f64) {
    let smoothing = |hz: f64| 1.0 - (-TAU * hz.min(rate * 0.45) / rate).exp();
    let low = smoothing(burst.low_hz);
    let high = smoothing(burst.high_hz * f64::midpoint(1.0, hardness));
    let shrink = decay(burst.seconds, rate);
    let mut level = 1.0;
    // Two smoothers in a row take the top off; what two more would keep is
    // the bottom, which is taken away.
    let mut top = [0.0; 2];
    let mut bottom = [0.0; 2];
    for sample in out {
        let mut value = noise.next();
        for memory in &mut top {
            *memory += high * (value - *memory);
            value = *memory;
        }
        for memory in &mut bottom {
            *memory += low * (value - *memory);
            value -= *memory;
        }
        *sample += single(value * level);
        level *= shrink;
    }
}

/// What is left after one sample of something that falls by 60 dB in `seconds`.
fn decay(seconds: f64, rate: f64) -> f64 {
    (-6.9 / (seconds * rate)).exp()
}

/// How many samples last `seconds`, but at least one.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn frames(seconds: f64, rate: f64) -> usize {
    // Small and positive, so the cast cannot lose anything that matters.
    ((seconds * rate).ceil() as usize).max(1)
}

#[allow(clippy::cast_precision_loss)]
fn count(frames: usize) -> f64 {
    frames as f64
}

#[allow(clippy::cast_possible_truncation)]
fn single(value: f64) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;
    const STILL: Motion = Motion {
        glide: 0.0,
        glide_seconds: 0.01,
        rise_seconds: 0.0,
    };

    /// A tenth of a second of one tone of 480 Hz, which is 100 samples a turn.
    fn tone(seconds: f64, motion: Motion) -> Vec<f32> {
        let mut out = vec![0.0; 4_800];
        let tone = Tone {
            hz: 480.0,
            level: 1.0,
            seconds,
        };
        ring(&mut out, std::iter::once(tone), motion, RATE);
        out
    }

    /// How often the sound goes from below zero to above it.
    fn turns(sound: &[f32]) -> usize {
        sound
            .iter()
            .zip(sound.iter().skip(1))
            .filter(|(before, after)| **before <= 0.0 && **after > 0.0)
            .count()
    }

    fn loudest(sound: &[f32]) -> f32 {
        sound
            .iter()
            .fold(0.0, |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn the_three_strokes_share_one_temporary_sample_buffer() {
        let cymbal = crate::Design::Cymbal(crate::Cymbal {
            seconds: 1.0,
            ping: 0.6,
            ring: 0.4,
            ..crate::Cymbal::RIDE
        });
        let used = allocation_counter::measure(|| {
            std::hint::black_box(cymbal.sounds(48_000));
        });
        // Three results, one work buffer, and less than one buffer for the
        // tones, knob descriptions and allocation headers together.
        let buffer = 48_000 * size_of::<f32>();
        assert!(used.bytes_total < (5 * buffer) as u64, "{used:?}");
    }

    #[test]
    fn a_silent_shimmer_is_not_worked_out() {
        let silent = [Shimmer {
            level: 0.0,
            count: 500,
            low_hz: 300.0,
            high_hz: 9_000.0,
            // Had it been, this would spoil every sample.
            low_seconds: f64::NAN,
            high_seconds: f64::NAN,
            rise_seconds: 0.0,
        }];
        let modes = [super::super::recipe::mode(480.0, 1.0, 0.1)];
        let plain = Recipe {
            seconds: 0.1,
            level: 1.0,
            modes: &modes,
            glide: super::super::recipe::STILL,
            shimmer: &[],
            bursts: &[],
            edge_hz: 5_000.0,
            drive: 1.5,
        };
        let with_it = Recipe {
            shimmer: &silent,
            ..plain
        };
        assert_eq!(strike(&with_it, 48_000), strike(&plain, 48_000));
    }

    #[test]
    fn a_tone_has_its_pitch_and_dies_away_in_its_time() {
        let sound = tone(0.1, STILL);
        assert!(turns(&sound).abs_diff(48) <= 1, "{}", turns(&sound));
        let (first, rest) = sound.split_at(100);
        assert!(loudest(first) > 0.9);
        let end = rest.get(rest.len() - 100..).unwrap_or_default();
        // 60 dB down is a thousandth.
        assert!((0.000_5..0.002).contains(&loudest(end)), "{}", loudest(end));
    }

    #[test]
    fn a_tone_matches_the_sine_it_stands_for() {
        for (index, sample) in (1_u16..).zip(tone(0.1, STILL)) {
            let time = f64::from(index) / RATE;
            let exact = (TAU * 480.0 * time).sin() * (-6.9 * time / 0.1).exp();
            assert!((f64::from(sample) - exact).abs() < 1e-4, "sample {index}");
        }
    }

    #[test]
    fn a_glide_starts_high_and_comes_to_rest() {
        let glide = Motion {
            glide: 1.0,
            glide_seconds: 0.07,
            ..STILL
        };
        let sound = tone(10.0, glide);
        let (first, rest) = sound.split_at(480);
        let (_, last) = rest.split_at(rest.len() - 480);
        // 4.8 turns at rest, and about three more on the way down.
        assert!(turns(first).abs_diff(8) <= 1, "{}", turns(first));
        assert!(turns(last) <= 5, "{}", turns(last));
    }

    #[test]
    fn a_tone_that_has_died_away_is_given_up() {
        let glide = Motion {
            glide: 1.0,
            ..STILL
        };
        // 60 dB down after a hundredth of a second, and inaudible soon after that.
        let sound = tone(0.01, glide);
        let (heard, over) = sound.split_at(1_000);
        assert!(heard.iter().skip(1).take(600).all(|sample| *sample != 0.0));
        assert!(over.iter().all(|sample| sample.to_bits() == 0));
    }

    #[test]
    fn a_rise_holds_the_start_back() {
        let slow = Motion {
            rise_seconds: 0.02,
            ..STILL
        };
        let (at_once, slowly) = (tone(10.0, STILL), tone(10.0, slow));
        let start = |sound: &[f32]| loudest(sound.get(..100).unwrap_or_default());
        assert!(start(&slowly) < start(&at_once) / 5.0);
        assert!(loudest(&slowly) > 0.9);
    }

    #[test]
    fn a_short_rise_reaches_full_level_without_changing_the_decay() {
        let rise = Motion {
            rise_seconds: 0.001,
            ..STILL
        };
        let plain = tone(1.0, STILL);
        let heard = tone(1.0, rise);
        let mut missing = 1.0_f32;
        let factor = single((-1.0 / (rise.rise_seconds * RATE)).exp());
        for (sample, full) in heard.iter().zip(plain) {
            assert_eq!(sample.to_bits(), (full * (1.0 - missing)).to_bits());
            missing *= factor;
        }
    }

    #[test]
    fn a_tone_too_high_for_the_sample_rate_is_left_out() {
        let mut out = vec![0.0; 100];
        let tone = Tone {
            hz: 23_000.0,
            level: 1.0,
            seconds: 1.0,
        };
        ring(&mut out, std::iter::once(tone), STILL, RATE);
        assert!(out.iter().all(|sample| sample.to_bits() == 0));
    }

    #[test]
    fn silence_is_not_scaled_up() {
        let mut silent = [0.0; 10];
        scale_to(&mut silent, 1.0);
        assert!(silent.iter().all(|sample| sample.to_bits() == 0));
    }
}
