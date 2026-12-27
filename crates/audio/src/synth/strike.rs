//! Turns a [`Recipe`] into sound, the way a drum does: a blow sets tones
//! ringing, each of which dies away at its own speed, and makes some noise.
//!
//! This runs when a sound is chosen, never on the audio thread, so it may
//! allocate. A cymbal has a few hundred tones that ring for seconds, so the
//! tones are worked out eight at a time (see [`Ringing`]).

use std::f64::consts::TAU;
use std::sync::Arc;

use super::recipe::{Burst, Mode, Motion, Recipe, Shimmer};
use super::{Noise, PEAK};
use crate::sound::{Sound, SoundSet};

const ACCENT: (f64, u32) = (1.0, 0x27D4_EB2F);

/// How hard a ghost stroke, a stroke and an accent hit, and where the noise of
/// each starts. This shapes their tone; how loud they are played is up to
/// the sequencer.
const HITS: [(f64, u32); 3] = [(0.4, 0x9E37_79B9), (0.7, 0x85EB_CA6B), ACCENT];

/// Where the random numbers that place the tones of a cymbal start. The same
/// for every hit: it is always the same cymbal.
const CYMBAL_SEED: u32 = 0xC2B2_AE35;

/// How many tones are worked out together, which the compiler turns into SIMD.
const LANES: usize = 8;
/// How many samples pass before a fast pitch drop is worked out again.
const BLOCK: usize = 32;
/// A group of tones is given up once all of them are weaker than this.
const INAUDIBLE: f32 = 1e-5;
/// The end of a sound is faded over this long, so it does not click.
const FADE_SECONDS: f64 = 0.01;
/// Vary the stick or beater for 20 ms, including a 5 ms join to the common tail.
const CONTACT_SECONDS: f64 = 0.020;

/// The sounds of a ghost stroke, a stroke and an accent on the same instrument.
pub(super) fn strike(recipe: &Recipe<'_>, sample_rate: u32) -> SoundSet {
    let rate = f64::from(sample_rate.max(1));
    let length = frames(recipe.seconds, rate);
    if recipe.level <= 0.0 {
        return SoundSet::from(silence(length));
    }
    let mut part = vec![0.0; length];
    SoundSet::from_hits(HITS.map(|strength| hit(recipe, strength, rate, &mut part, true)))
}

/// The metronome repeats one accent. It needs neither a softer layer
/// nor a choice of attacks.
pub(super) fn accent(recipe: &Recipe<'_>, sample_rate: u32) -> Sound {
    let rate = f64::from(sample_rate.max(1));
    let mut part = vec![0.0; frames(recipe.seconds, rate)];
    hit(recipe, ACCENT, rate, &mut part, false).0
}

fn silence(length: usize) -> Sound {
    std::iter::repeat_n(0.0, length).collect()
}

/// One hit. Every strength has the same peak, so that how loud a stroke is
/// depends only on its gain.
fn hit(
    recipe: &Recipe<'_>,
    (hardness, seed): (f64, u32),
    rate: f64,
    part: &mut [f32],
    vary_attack: bool,
) -> (Sound, Option<[Sound; 2]>) {
    // Mix straight into the shared sound. Only this hit owns it until it is ready.
    let mut sound = silence(part.len());
    let mix = Arc::make_mut(&mut sound);
    let edge = recipe.edge_hz * hardness;
    for group in recipe.resonances.iter().filter(|group| group.level > 0.0) {
        let modes = group.modes.iter().map(|mode| Mode {
            level: mode.level * softened(mode.hz, edge),
            ..*mode
        });
        add_part(mix, part, group.level, |part| {
            ring(part, modes, group.motion, hardness, rate);
        });
    }

    // A knob at its lowest leaves a shimmer silent, and working out hundreds of
    // tones that nobody hears is most of the work.
    for shimmer in recipe.shimmer.iter().filter(|part| part.level > 0.0) {
        add_part(mix, part, shimmer.level, |part| {
            ring(part, tones(shimmer, edge), shimmer.motion, hardness, rate);
        });
    }

    // Keep the head or cymbal fixed and vary just the noise that excites it.
    // With no stick, wires or wash there is nothing to vary.
    let length = frames(CONTACT_SECONDS, rate);
    let mut attacks = mix
        .get(..length)
        .filter(|_| vary_attack && recipe.bursts.iter().any(|burst| burst.level > 0.0))
        .map(|prefix| std::array::from_fn(|_| Arc::<[f32]>::from(prefix)));
    let peak = PEAK * single(recipe.level);
    excite(recipe, hardness, seed, rate, part, mix);
    fade_end(mix, rate);
    scale_to(mix, peak);
    if let Some(alternatives) = &mut attacks {
        let work = part.get_mut(..length).unwrap_or_default();
        let original = mix.get(..length).unwrap_or_default();
        // Two more repeatable contacts, chosen for an even attack and a
        // clear difference between the three strengths across the kit.
        for (alternate, rotation) in alternatives.iter_mut().zip([11, 16]) {
            let contact = Arc::make_mut(alternate);
            excite(
                recipe,
                hardness,
                seed.rotate_left(rotation),
                rate,
                work,
                contact,
            );
            join(contact, original, peak);
        }
    }
    (sound, attacks)
}

/// Join the new attack to the original over its last quarter. Its loudest
/// sample can fall inside the crossfade, so set the peak of the mix.
fn join(contact: &mut [f32], original: &[f32], peak: f32) {
    let fade = count((contact.len() / 4).max(1));
    let weight = |left| single((count(left) / fade).min(1.0));
    let mut gain = f32::MAX;
    for (left, (sample, main)) in contact.iter_mut().zip(original).rev().enumerate() {
        let w = weight(left);
        *sample *= w;
        if *sample != 0.0 {
            // How much room this sample has before it reaches +peak or -peak.
            let room = peak - (1.0 - w) * main * sample.signum();
            gain = gain.min(room / sample.abs());
        }
    }
    for (left, (sample, main)) in contact.iter_mut().zip(original).rev().enumerate() {
        *sample = *sample * gain + main * (1.0 - weight(left));
    }

    // Equal peaks can sound uneven. Bring the attacks close in energy with
    // a cubic curve that fixes zero and both peaks. Limiting its coefficient
    // to half keeps it increasing. The correction fades out with the attack.
    let energy = |sound: &[f32]| sound.iter().map(|x| x * x).sum::<f32>();
    let ratio = (energy(original) / energy(contact).max(f32::MIN_POSITIVE)).sqrt();
    let change = ((ratio - 1.0) * 1.5).clamp(-0.5, 0.5);
    for (left, sample) in contact.iter_mut().rev().enumerate() {
        let height = *sample / peak.max(f32::MIN_POSITIVE);
        *sample *= 1.0 + weight(left) * change * (1.0 - height * height);
    }
}

fn excite(
    recipe: &Recipe<'_>,
    hardness: f64,
    seed: u32,
    rate: f64,
    part: &mut [f32],
    mix: &mut [f32],
) {
    let mut noise = Noise(seed);
    // Keep the noise position of later bursts if an earlier knob is off.
    // A silent part after the last audible burst needs no work at all.
    let bursts = recipe
        .bursts
        .iter()
        .rposition(|b| b.level > 0.0)
        .map_or(0, |last| last + 1);
    for burst in recipe.bursts.iter().take(bursts) {
        if burst.level <= 0.0 {
            noise.skip(draws(part.len(), rate));
            continue;
        }
        let level = burst.level * hardness.powf(burst.bite);
        add_part(mix, part, level, |part| {
            rattle(part, burst, hardness, &mut noise, rate);
        });
    }
    if recipe.reflections > 0.0 {
        reflect(mix, part, recipe.reflections, rate);
    }
    scale_to(mix, single(recipe.drive * hardness));
    for sample in mix {
        *sample = sample.tanh();
    }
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
        if scale.is_finite() {
            for sample in sound {
                *sample *= scale;
            }
        } else {
            // A tiny layer in a custom sound can make the ratio overflow.
            // Dividing first keeps even the quietest nonzero layer bounded.
            for sample in sound {
                *sample = (*sample / loudest) * peak;
            }
        }
    }
}

/// A few early reflections give a close drum some space. No feedback:
/// the first strike stays where it is and there is no extra tail to play.
fn reflect(mix: &mut [f32], part: &mut [f32], level: f64, rate: f64) {
    // Muffle the return a little, as the air and the walls do.
    let smooth = single(1.0 - (-TAU * 5_800.0 / rate).exp());
    let mut last = 0.0;
    for (sample, direct) in part.iter_mut().zip(mix.iter()) {
        last += smooth * (direct - last);
        *sample = last;
    }
    for (delay, weight) in [
        (0.0053, 0.86),
        (0.0091, -0.93),
        (0.0123, 0.78),
        (0.0206, -0.62),
        (0.0283, 0.43),
    ] {
        let gain = single(weight * level);
        for (sum, reflected) in mix.iter_mut().skip(frames(delay, rate)).zip(part.iter()) {
            *sum += reflected * gain;
        }
    }
}

/// Only the complete sound fades out. A contact blends into it instead.
fn fade_end(mix: &mut [f32], rate: f64) {
    let fade = frames(FADE_SECONDS, rate).min(mix.len());
    let step = single(1.0 / count(fade));
    let mut left = 0.0;
    for sample in mix.iter_mut().rev().take(fade) {
        *sample *= left;
        left += step;
    }
}

/// The tones of a cymbal: evenly spread, each moved a little at random, with
/// random levels.
fn tones(shimmer: &Shimmer, edge: f64) -> impl Iterator<Item = Mode> {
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
        Mode {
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
    fn tune(&mut self, tones: &[Option<Mode>; LANES], pitch: f64, rate: f64) {
        let turns = self.cos.iter_mut().zip(&mut self.sin);
        for ((turn_cos, turn_sin), tone) in turns.zip(tones.iter().flatten()) {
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

    /// Stops spent tones and tells whether the whole group can stop.
    fn finish_block(&mut self) -> bool {
        let mut silent = true;
        for (x, y) in self.across.iter_mut().zip(&mut self.height) {
            let level = x.abs().max(y.abs());
            silent &= level < INAUDIBLE;
            // A short tone can enter subnormal arithmetic while its neighbours
            // are still ringing. Stop it well after it can affect the sum.
            if level < 1e-30 {
                *x = 0.0;
                *y = 0.0;
            }
        }
        silent
    }
}

/// Adds tones to `out`. Those too high for the sample rate are left out.
fn ring(
    out: &mut [f32],
    tones: impl Iterator<Item = Mode>,
    motion: Motion,
    hardness: f64,
    rate: f64,
) {
    let (glide, settle, rise_seconds, block_size) = match motion {
        Motion::Glide {
            amount,
            seconds,
            rise_seconds,
        } => {
            // A cymbal settles much more slowly than a drum head. At 48 kHz
            // its pitch moves less than 0.14 cent in the first 256 samples.
            let size = if seconds > 1.0 { 8 * BLOCK } else { BLOCK };
            (
                amount * hardness,
                decay(seconds, rate / count(size)),
                rise_seconds,
                size,
            )
        }
        Motion::Rise(seconds) => (0.0, 0.0, seconds, BLOCK),
    };
    let rise = single((-1.0 / (rise_seconds.max(1e-9) * rate)).exp());
    let highest = rate * 0.45 / (1.0 + glide);
    let mut audible = tones.filter(|tone| tone.hz < highest).peekable();
    while audible.peek().is_some() {
        let tones = std::array::from_fn(|_| audible.next());
        let mut ringing = Ringing::default();
        for (across, tone) in ringing.across.iter_mut().zip(tones.iter().flatten()) {
            *across = single(tone.level);
        }
        ringing.tune(&tones, 1.0, rate);
        let mut above = glide;
        let mut missing = f32::from(rise_seconds > 0.0);
        for block in out.chunks_mut(block_size) {
            if above > 1e-4 {
                ringing.tune(&tones, 1.0 + above, rate);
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
            if ringing.finish_block() {
                break;
            }
        }
    }
}

// Render noise at up to 48 kHz. Drawing it afresh at a faster rate can
// change the balance of stick and wash against the ringing tones.
const NOISE_HZ: f64 = 48_000.0;

fn draws(length: usize, rate: f64) -> usize {
    // Both rates are whole numbers. Divide last to avoid an extra draw.
    round_up(count(length) * rate.min(NOISE_HZ) / rate)
}

/// Upsample from 48 kHz by Catmull–Rom interpolation. Zero neighbours
/// let the first and last samples meet the silence outside the burst.
fn stretch(samples: impl Iterator<Item = f64>, out: &mut [f32], rate: f64) {
    let mut padded = samples.chain([0.0; 3]);
    let mut window = [
        0.0,
        padded.next().unwrap_or_default(),
        padded.next().unwrap_or_default(),
    ];
    let mut phase = 0.0;
    let inverse = rate.recip();
    let mut output = out.iter_mut();
    for after in padded {
        let [before, start, end] = window;
        let linear = end - before;
        let quadratic = 2.0 * before - 5.0 * start + 4.0 * end - after;
        let cubic = 3.0 * (start - end) + after - before;
        while phase < rate {
            let Some(sample) = output.next() else {
                return;
            };
            let t = phase * inverse;
            *sample = single(start + 0.5 * t * (linear + t * (quadratic + t * cubic)));
            phase += NOISE_HZ;
        }
        phase -= rate;
        window = [start, end, after];
    }
}

/// Fill the empty buffer with a burst. A softer hit makes a duller one.
fn rattle(out: &mut [f32], burst: &Burst, hardness: f64, noise: &mut Noise, output_rate: f64) {
    let length = draws(out.len(), output_rate);
    let rate = output_rate.min(NOISE_HZ);
    let smoothing = |hz: f64| 1.0 - (-TAU * hz.min(rate * 0.45) / rate).exp();
    let low = smoothing(burst.low_hz);
    let high = smoothing(burst.high_hz * f64::midpoint(1.0, hardness));
    let shrink = decay(burst.seconds, rate);
    let mut level = 1.0;
    // Two smoothers in a row take the top off; what two more would keep is
    // the bottom, which is taken away.
    let mut top = [0.0; 2];
    let mut bottom = [0.0; 2];
    // At 16 decay times even the largest value the filters can return
    // rounds to zero in f32. The stick can be that short beside a cymbal.
    let active = frames(16.0 * burst.seconds, rate).min(length);
    let samples = (0..active).map(|_| {
        let mut value = noise.next();
        for memory in &mut top {
            *memory += high * (value - *memory);
            value = *memory;
        }
        for memory in &mut bottom {
            *memory += low * (value - *memory);
            value -= *memory;
        }
        let sample = value * level;
        level *= shrink;
        sample
    });
    if output_rate > NOISE_HZ {
        stretch(samples, out, output_rate);
    } else {
        for (sample, value) in out.iter_mut().zip(samples) {
            *sample = single(value);
        }
    }
    // A silent or exhausted layer still advances the following wash.
    noise.skip(length.saturating_sub(active));
    // The wires and air answer a little later than the stick.
    if burst.rise_seconds > 0.0 {
        let rise = frames(burst.rise_seconds, output_rate);
        let step = 1.0 / count(rise);
        for (frame, sample) in out.iter_mut().take(rise).enumerate() {
            *sample *= single(count(frame) * step);
        }
    }
}

/// What is left after one sample of something that falls by 60 dB in `seconds`.
fn decay(seconds: f64, rate: f64) -> f64 {
    (-6.9 / (seconds * rate)).exp()
}

/// How many samples last `seconds`, but at least one.
fn frames(seconds: f64, rate: f64) -> usize {
    round_up(seconds * rate).max(1)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "The number of samples in a sound is small and non-negative."
)]
fn round_up(samples: f64) -> usize {
    samples.ceil() as usize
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
    const STILL: Motion = Motion::Rise(0.0);

    /// A tenth of a second of one tone of 480 Hz, which is 100 samples a turn.
    fn tone(seconds: f64, motion: Motion) -> Vec<f32> {
        let mut out = vec![0.0; 4_800];
        let tone = Mode {
            hz: 480.0,
            level: 1.0,
            seconds,
        };
        ring(&mut out, std::iter::once(tone), motion, 1.0, RATE);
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
    fn a_late_peak_survives_the_join_without_a_jump_at_the_end() {
        let mut original = [0.2; 20];
        // The loudest new sample falls halfway through the five-sample fade.
        let contact: [f32; 20] = std::array::from_fn(|i| if i == 17 { -1.0 } else { 0.05 });
        for sign in [1.0, -1.0] {
            let mut attack = contact;
            original.fill(sign * 0.2);
            join(&mut attack, &original, 0.4);
            assert!((loudest(&attack) - 0.4).abs() < 1e-6);
            assert_eq!(attack.last(), original.last());
            assert!(attack.iter().all(|sample| sample.is_finite()));
        }
    }

    #[test]
    fn a_fast_decay_stops_before_it_becomes_subnormal() {
        let mut ringing = Ringing {
            across: [1e-32, 1e-32, 0.3, 0.0, 0.0, 0.0, 0.0, 0.0],
            height: [1e-32, 0.3, 1e-32, 0.0, 0.0, 0.0, 0.0, 0.0],
            ..Ringing::default()
        };
        assert!(!ringing.finish_block());
        // A point crossing an axis is still moving on the other one.
        let [gone, crossing, audible, ..] = ringing.across;
        let [gone_y, audible_y, crossing_y, ..] = ringing.height;
        assert_eq!([gone, gone_y].map(f32::to_bits), [0, 0]);
        assert!(crossing > 0.0 && crossing_y > 0.0);
        assert!(audible > 0.2 && audible_y > 0.2);
    }

    #[test]
    fn the_three_strokes_share_one_temporary_sample_buffer() {
        let cymbal = crate::Design::Cymbal(crate::Cymbal {
            seconds: 1.0,
            ping: 0.6,
            ring: 0.4,
            level: 1.0,
            stick: 0.8,
            wash: 0.4,
            brightness: 0.5,
            body: 0.9,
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
            motion: STILL,
        }];
        let modes = [super::super::recipe::mode(480.0, 1.0, 0.1)];
        let plain = Recipe {
            seconds: 0.1,
            level: 1.0,
            resonances: &[super::super::recipe::resonance(&modes, 1.0, 0.0)],
            shimmer: &[],
            bursts: &[],
            edge_hz: 5_000.0,
            reflections: 0.0,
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

    fn sine(hz: f64, seconds: f64, time: f64) -> f64 {
        (TAU * hz * time).sin() * (-6.9 * time / seconds).exp()
    }

    #[test]
    fn a_partial_group_adds_its_last_tone_without_a_heap_buffer() {
        use super::super::recipe::mode;
        let group = [mode(480.0, 0.1, 0.3); LANES];
        let last = mode(960.0, 0.5, 0.4);
        let too_high = mode(23_000.0, 1.0, 0.3);
        let mut actual = [0.0; 96];
        let cost = allocation_counter::measure(|| {
            let all = group.into_iter().chain([too_high, last]);
            ring(&mut actual, all, STILL, 1.0, RATE);
        });
        assert_eq!(cost.count_total, 0);
        // Calculate the expected sum independently of the lane packing.
        for (frame, sample) in (1_u16..).zip(actual) {
            let time = f64::from(frame) / RATE;
            let expected =
                count(LANES) * 0.1 * sine(480.0, 0.3, time) + 0.5 * sine(960.0, 0.4, time);
            assert!((f64::from(sample) - expected).abs() < 1e-4);
        }
    }

    #[test]
    fn a_tone_matches_the_sine_it_stands_for() {
        for (index, sample) in (1_u16..).zip(tone(0.1, STILL)) {
            let time = f64::from(index) / RATE;
            let exact = sine(480.0, 0.1, time);
            assert!((f64::from(sample) - exact).abs() < 1e-4, "sample {index}");
        }
    }

    #[test]
    fn a_glide_starts_high_and_comes_to_rest() {
        let glide = Motion::Glide {
            amount: 1.0,
            seconds: 0.07,
            rise_seconds: 0.0,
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
        let glide = Motion::Glide {
            amount: 1.0,
            seconds: 0.01,
            rise_seconds: 0.0,
        };
        // 60 dB down after a hundredth of a second, and inaudible soon after that.
        let sound = tone(0.01, glide);
        let (heard, over) = sound.split_at(1_000);
        assert!(heard.iter().skip(1).take(600).all(|sample| *sample != 0.0));
        assert!(over.iter().all(|sample| sample.to_bits() == 0));
    }

    #[test]
    fn a_rise_holds_the_start_back() {
        let slow = Motion::Rise(0.02);
        let (at_once, slowly) = (tone(10.0, STILL), tone(10.0, slow));
        let start = |sound: &[f32]| loudest(sound.get(..100).unwrap_or_default());
        assert!(start(&slowly) < start(&at_once) / 5.0);
        assert!(loudest(&slowly) > 0.9);
    }

    #[test]
    fn a_short_rise_reaches_full_level_without_changing_the_decay() {
        let seconds = 0.001;
        let rise = Motion::Rise(seconds);
        let plain = tone(1.0, STILL);
        let heard = tone(1.0, rise);
        let mut missing = 1.0_f32;
        let factor = single((-1.0 / (seconds * RATE)).exp());
        for (sample, full) in heard.iter().zip(plain) {
            assert_eq!(sample.to_bits(), (full * (1.0 - missing)).to_bits());
            missing *= factor;
        }
    }

    #[test]
    fn turning_down_an_earlier_burst_does_not_change_the_next_one() {
        use super::super::recipe::burst;
        let silent = burst(0.0, (500.0, 2_500.0), 0.1, 0.4);
        let wash = burst(0.7, (200.0, 1_300.0), 0.05, 0.5);
        let play = |bursts: &[Burst], seed, rate| {
            let recipe = Recipe {
                seconds: 0.002,
                level: 1.0,
                resonances: &[],
                shimmer: &[],
                bursts,
                edge_hz: 5_000.0,
                reflections: 0.0,
                drive: 1.5,
            };
            let mut out = [0.0; 96];
            excite(&recipe, 1.0, seed, rate, &mut [0.0; 96], &mut out);
            out
        };
        for (rate, expected) in [(RATE, 96), (88_200.0, 53), (192_000.0, 24)] {
            let combined = play(&[silent, wash], 17, rate);
            let mut later = Noise(17);
            for _ in 0..expected {
                later.next();
            }
            assert!(combined.iter().any(|sample| sample.is_normal()));
            assert_eq!(combined, play(&[wash], later.0, rate));
        }
    }

    #[test]
    fn double_rate_keeps_each_sample_and_fills_the_gaps_to_silence() {
        let mut out = [0.0; 14];
        stretch([0.0, 1.0, 0.0, -1.0, 0.0].into_iter(), &mut out, 96_000.0);
        // The middle of each interval has weights [-1, 9, 9, -1] / 16.
        assert_eq!(
            out,
            [
                0.0, 0.5625, 1.0, 0.625, 0.0, -0.625, -1.0, -0.5625, 0.0, 0.0625, 0.0, 0.0, 0.0,
                0.0
            ]
        );
    }

    #[test]
    fn a_burst_ending_between_noise_draws_keeps_the_next_one_in_step() {
        for seconds in [0.0009, 0.1] {
            let tick = super::super::recipe::burst(1.0, (500.0, 3_000.0), seconds, 0.7);
            // End between draws, once during the burst and once past its end.
            let mut noise = Noise(17);
            rattle(&mut [0.0; 1_599], &tick, 1.0, &mut noise, 88_200.0);
            let mut full = Noise(17);
            // 1,599 samples last just over 870 periods of 48 kHz.
            for _ in 0..871 {
                full.next();
            }
            assert_eq!(noise.next().to_bits(), full.next().to_bits());
        }
    }

    #[test]
    fn a_short_tick_keeps_the_following_wash_in_step() {
        let tick = super::super::recipe::burst(1.0, (500.0, 3_000.0), 0.001, 0.7);
        let mut out = [0.0; 1_200];
        let mut noise = Noise(17);
        rattle(&mut out, &tick, 1.0, &mut noise, RATE);
        let mut full = Noise(17);
        for _ in &out {
            full.next();
        }
        assert_eq!(noise.next().to_bits(), full.next().to_bits());
        // Even what is far below audibility stays until it rounds to zero.
        assert!(out.iter().skip(480).take(48).any(|s| s.is_normal()));
        assert!(out.iter().skip(768).all(|s| s.to_bits() == 0));
    }

    #[test]
    fn the_wires_build_up_after_the_stick_lands() {
        let stick = super::super::recipe::burst(1.0, (500.0, 3_000.0), 0.1, 0.7);
        let wires = stick.rising(0.004);
        let mut direct = [0.0; 480];
        let mut delayed = [0.0; 480];
        rattle(&mut direct, &stick, 1.0, &mut Noise(17), RATE);
        rattle(&mut delayed, &wires, 1.0, &mut Noise(17), RATE);
        assert!(loudest(&direct) > 0.01);
        for (frame, (a, b)) in direct.into_iter().zip(delayed).enumerate() {
            let gain = single(count(frame.min(192)) / 192.0);
            assert!((b - a * gain).abs() < 1e-6, "frame {frame}");
        }
    }

    #[test]
    fn the_room_leaves_the_attack_alone_and_does_not_feed_back()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut hit = vec![0.0; 2_400];
        *hit.first_mut().ok_or("no attack")? = 1.0;
        // The scratch buffer may still hold sound from an earlier layer.
        let mut scratch = vec![1.0; hit.len()];
        reflect(&mut hit, &mut scratch, 0.2, RATE);
        let (first, rest) = hit.split_first().ok_or("no attack")?;
        assert_eq!(first.to_bits(), 1.0_f32.to_bits());
        assert!(loudest(rest.get(..240).ok_or("first 5 ms")?) < 1e-6);
        let first_echo = rest.get(240..290).ok_or("first reflection")?;
        assert!((0.08..0.1).contains(&loudest(first_echo)));
        assert!(loudest(rest.get(1_440..).ok_or("after 30 ms")?) < 1e-6);
        Ok(())
    }

    #[test]
    fn a_tone_too_high_for_the_sample_rate_is_left_out() {
        let mut out = vec![0.0; 100];
        let tone = Mode {
            hz: 23_000.0,
            level: 1.0,
            seconds: 1.0,
        };
        ring(&mut out, std::iter::once(tone), STILL, 1.0, RATE);
        assert!(out.iter().all(|sample| sample.to_bits() == 0));
    }

    #[test]
    fn silence_is_not_scaled_up() {
        let mut silent = [0.0; 10];
        scale_to(&mut silent, 1.0);
        assert!(silent.iter().all(|sample| sample.to_bits() == 0));
    }

    #[test]
    fn one_millisecond_attack_has_the_expected_gain_at_three_instants() -> Result<(), &'static str>
    {
        let plain = tone(1.0, STILL);
        let struck = tone(1.0, Motion::Rise(0.001));
        for (frame, expected) in [(24, 0.393_469_f32), (48, 0.632_121), (144, 0.950_213)] {
            let gain =
                struck.get(frame).ok_or("short hit")? / plain.get(frame).ok_or("short plain")?;
            assert!((gain - expected).abs() < 0.000_01, "frame {frame}: {gain}");
        }
        Ok(())
    }
}
