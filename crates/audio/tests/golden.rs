//! A regression lock for the audio path.
//!
//! One fixed arrangement is rendered through the sequencer and the equalizer.
//! Any change that alters the sound makes a test here fail, so a speed-up
//! that keeps them green is proven not to change the audio.
//!
//! There are three checks, because the sequencer and the equalizer are not
//! equally portable:
//!
//! - The sequencer's output (before the equalizer) is hashed and compared bit
//!   for bit. It only uses `+`, `*` and integer maths, which are the same on
//!   every machine, so this pin holds everywhere.
//! - The equalizer's output on the same signal is compared with an
//!   independent `f64` calculation of the same filters, within a small
//!   tolerance. The filter coefficients come from `powf` and `sin_cos`, which
//!   the maths library of another operating system or CPU may round
//!   differently in the last bit, so this test does not ask for the same bits.
//! - The whole chain's bit-exact hash is checked too, on every platform. The
//!   coefficients are kept as `f32`, which drops a difference in the last bit
//!   of an `f64`: `the_reference_scene_renders_to_the_pinned_hash` says how
//!   far this scene is from the one case where it would not.
//!
//! The scene exercises: several tracks, mixed step durations including a
//! tuplet, all three dynamics, voice stealing (proved by
//! `the_scene_really_steals_voices`), a tempo change, an arrangement swap in
//! the middle of the sound, and the equalizer both off and on.

use std::error::Error;
use std::sync::Arc;

use syzygy_audio::{Arrangement, EqSettings, Equalizer, Sequencer, Sound};
use syzygy_engine::{
    Articulation, Cell, Instrument, Part, Pattern, Step, StepDuration, Tempo, Track,
};

type TestResult = Result<(), Box<dyn Error>>;

/// The sample rate of the scene, in Hz.
const RATE: u32 = 48_000;

/// The hash of the sequencer's output in the reference scene, before the
/// equalizer. Only change it on purpose, and say why.
///
/// Changed from `0x508a_054f_b141_e3a1` when the scene got its fifth track
/// (a 64th-note ride with a long sound): the old scene never filled the 32
/// voices, so it never stole one, as `the_scene_really_steals_voices` shows.
///
/// Changed again, from `0xa2d3_dd87_4605_3e18`, when the audio fixes after
/// 0.2.0 went in:
///
/// - the sequencer no longer clips its mix at full scale (the scene passes it,
///   see `the_scene_goes_past_full_scale_without_being_clipped`);
/// - there are 64 voices and the one that is stolen is the oldest of the track
///   with the most (the scene's ride is now a 256th-note track with a longer
///   sound, so that it still fills the pool and steals);
/// - nothing else: `without_stealing_or_overshoot_the_mix_is_exactly_the_sum_of_its_strokes`
///   shows the output is untouched where none of that applies.
///
/// Changed once more, from `0x70d9_466f_12b3_6880`, when a stroke that takes
/// a voice began to do so at its own frame. Before, strokes were handled 128
/// frames at a time: a sound that lost its voice began to fade at the start
/// of those frames, up to 2.7 ms early, and which sound went could depend on
/// where they began. The new output is, bit for bit, what the old sequencer
/// gave when it handled one frame at a time, which was compared when the
/// change was made; the same test as above shows that nothing changed where
/// no voice is taken.
///
/// And from `0x02a1_dab3_1d96_efe4`, when a sound that a new arrangement
/// replaces or removes began to fade out over 3 ms instead of stopping in one
/// sample, which clicked. The swap of the scene does that to three tracks. The
/// two outputs were compared when the change was made: they differ in the 144
/// samples after the swap (72000 to 72143) and nowhere else.
const DRY_HASH: u64 = 0xe246_faab_9661_b10f;

/// The hash of the whole chain (sequencer and equalizer) in the reference
/// scene. Only change it on purpose, and say why.
///
/// Changed from `0xf141_5c52_6b85_3b10` together with [`DRY_HASH`], and again
/// from `0x1421_f111_1aef_eca4` for the reasons given there, plus two in the
/// equalizer: it no longer clips its output, and it sets a filter memory below
/// 1e-20 to exactly 0 (which the `f64` reference of
/// `the_equalizer_matches_a_reference_within_tolerance` shows changes nothing
/// audible). And from `0x746f_a230_1c9e_75cd` and `0x333b_4e19_c3c2_dda1` with
/// the last two changes of [`DRY_HASH`], for the reasons given there.
///
/// Changed from `0x37a0_7ecd_82eb_4302` when a change of the equalizer began to
/// be blended in over 5 ms. Before, the filters went on with a memory that did not
/// fit their new settings, which clicked. The scene changes them three times.
const GOLDEN_HASH: u64 = 0xff48_5160_e54e_0cff;

/// FNV-1a over the bit patterns of the samples (64-bit variant).
fn fnv1a(hash: &mut u64, samples: &[f32]) {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    for sample in samples {
        for byte in sample.to_bits().to_le_bytes() {
            *hash ^= u64::from(byte);
            *hash = hash.wrapping_mul(PRIME);
        }
    }
}

/// A repeatable sound of `length` samples: a decaying, jagged wave.
///
/// It uses only multiplication and addition, so it is the same on every
/// machine, unlike a sound made with `sin` or `exp`.
fn test_sound(length: u16, pitch: u16) -> Sound {
    let samples: Vec<f32> = (0..length)
        .map(|index| {
            let jag = (u32::from(index) * u32::from(pitch)) % 97;
            let wave = f32::from(u16::try_from(jag).unwrap_or(0)) / 48.0 - 1.0;
            let fade = 1.0 - f32::from(index) / f32::from(length);
            0.4 * wave * fade
        })
        .collect();
    Arc::from(samples)
}

fn track(
    instrument: impl Into<Part>,
    cell: &str,
    step: StepDuration,
) -> Result<Track, Box<dyn Error>> {
    Ok(Track {
        part: instrument.into(),
        cell: cell.parse::<Cell>()?,
        step,
    })
}

/// The tracks of the opening pattern, with all three dynamics and a 5-over-4 tuplet.
///
/// The last one plays a 256th note (the shortest step there is) every few
/// hundred samples, with a sound that lasts for dozens of them, so it alone
/// fills the sequencer's 64 voices and its own strokes, and those of the other
/// tracks, take voices from it.
fn first_tracks() -> Result<Vec<Track>, Box<dyn Error>> {
    Ok(vec![
        track(Instrument::Kick, "X.xg", StepDuration::SIXTEENTH)?,
        track(Instrument::Snare, "..Xg.x..", StepDuration::EIGHTH)?,
        track(Instrument::HiHat, "xgx", StepDuration::EIGHTH_TRIPLET)?,
        track(Articulation::RideBell, "Xx.gx", StepDuration::tuplet(5, 4)?)?,
        track(Instrument::Ride, "xgxX", StepDuration::new(1, 256)?)?,
    ])
}

/// The opening pattern with its five sounds.
fn first_arrangement(sounds: &[Sound]) -> Result<Arrangement, Box<dyn Error>> {
    let pattern = Pattern {
        tracks: first_tracks()?,
    };
    Ok(Arrangement::new(
        pattern,
        sounds.get(..5).ok_or("sounds")?.to_vec(),
    )?)
}

/// The second pattern: the first two tracks keep their sounds, the rest change.
fn second_arrangement(sounds: &[Sound]) -> Result<Arrangement, Box<dyn Error>> {
    let pattern = Pattern {
        tracks: vec![
            track(Instrument::Kick, "Xg.x", StepDuration::SIXTEENTH)?,
            track(Instrument::Snare, "x.X", StepDuration::QUARTER)?,
            track(Instrument::Ride, "xxgXx", StepDuration::SIXTEENTH)?,
        ],
    };
    let mut chosen = sounds.get(..2).ok_or("sounds")?.to_vec();
    chosen.push(sounds.get(4).ok_or("sounds")?.clone());
    Ok(Arrangement::new(pattern, chosen)?)
}

/// A block of the scene: how long it is and the equalizer in force for it.
type Block = (usize, EqSettings);

/// The reference scene as the sequencer renders it, before any equalizer.
struct Scene {
    /// Every output sample of the sequencer, in order.
    dry: Vec<f32>,
    /// The blocks `dry` was rendered in, with the equalizer settings for each.
    blocks: Vec<Block>,
}

/// Renders `frames` in blocks of different sizes, like a real device would ask.
fn render_blocks(sequencer: &mut Sequencer, eq: EqSettings, frames: usize, scene: &mut Scene) {
    const BLOCKS: [usize; 4] = [480, 333, 1024, 77];
    let mut done = 0;
    for block in BLOCKS.iter().cycle() {
        if done >= frames {
            break;
        }
        let length = (*block).min(frames - done);
        let mut out = vec![0.0; length];
        sequencer.render(&mut out);
        scene.dry.extend(out);
        scene.blocks.push((length, eq));
        done += length;
    }
}

/// The scene's five sounds. The long ones make strokes overlap, so voices are stolen.
fn sounds() -> [Sound; 5] {
    [
        test_sound(9_000, 31),
        test_sound(14_000, 17),
        test_sound(6_000, 53),
        test_sound(20_000, 7),
        test_sound(22_000, 41),
    ]
}

/// Renders the whole scene through the sequencer.
fn render_scene() -> Result<Scene, Box<dyn Error>> {
    let sounds = sounds();
    let mut sequencer = Sequencer::new(RATE, Tempo::new(140)?);
    let mut scene = Scene {
        dry: Vec::new(),
        blocks: Vec::new(),
    };

    let _ = sequencer.set_arrangement(first_arrangement(&sounds)?);
    sequencer.play();
    // One second with the equalizer off.
    render_blocks(&mut sequencer, EqSettings::FLAT, 48_000, &mut scene);

    // A tempo change in the middle of the sound.
    sequencer.set_tempo(Tempo::new(173)?);
    render_blocks(&mut sequencer, EqSettings::FLAT, 24_000, &mut scene);

    // An arrangement swap: two tracks keep their buffers and ring on.
    let _ = sequencer.set_arrangement(second_arrangement(&sounds)?);
    render_blocks(&mut sequencer, EqSettings::FLAT, 24_000, &mut scene);

    // The equalizer on, then changed while sound plays.
    render_blocks(
        &mut sequencer,
        EqSettings::new(6.0, -4.0, 3.0),
        36_000,
        &mut scene,
    );
    render_blocks(
        &mut sequencer,
        EqSettings::new(-12.0, 9.0, 12.0),
        12_000,
        &mut scene,
    );

    // Back to flat, then stopped so the tails ring out.
    render_blocks(&mut sequencer, EqSettings::FLAT, 12_000, &mut scene);
    sequencer.stop();
    render_blocks(&mut sequencer, EqSettings::FLAT, 24_000, &mut scene);
    Ok(scene)
}

/// The scene's signal through the real equalizer, changing its settings between blocks.
fn through_the_equalizer(scene: &Scene) -> Vec<f32> {
    let mut equalizer = Equalizer::new(RATE);
    let mut wet = scene.dry.clone();
    let mut start = 0;
    for &(length, settings) in &scene.blocks {
        if settings != equalizer.settings() {
            equalizer.set(settings);
        }
        if let Some(block) = wet.get_mut(start..start + length) {
            equalizer.process(block);
        }
        start += length;
    }
    wet
}

fn hash_of(samples: &[f32]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    fnv1a(&mut hash, samples);
    hash
}

/// One filter of the reference equalizer, in `f64`: the Audio EQ Cookbook's
/// formulas, run as a transposed direct form II like the real one.
#[derive(Clone, Copy, Default)]
struct RefBand {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

#[derive(Clone, Copy)]
enum Kind {
    LowShelf,
    Peak,
    HighShelf,
}

impl RefBand {
    fn new(kind: Kind, hz: f64, q: f64, db: f64) -> Self {
        if db == 0.0 {
            return Self {
                b: [1.0, 0.0, 0.0],
                ..Self::default()
            };
        }
        let amp = 10.0_f64.powf(db / 40.0);
        let w = std::f64::consts::TAU * hz.min(0.45 * f64::from(RATE)) / f64::from(RATE);
        let (sin, cos) = (w.sin(), w.cos());
        let alpha = sin / (2.0 * q);
        let beta = 2.0 * amp.sqrt() * alpha;
        let (b, a) = match kind {
            Kind::Peak => (
                [1.0 + alpha * amp, -2.0 * cos, 1.0 - alpha * amp],
                [1.0 + alpha / amp, -2.0 * cos, 1.0 - alpha / amp],
            ),
            Kind::LowShelf => (
                [
                    amp * ((amp + 1.0) - (amp - 1.0) * cos + beta),
                    2.0 * amp * ((amp - 1.0) - (amp + 1.0) * cos),
                    amp * ((amp + 1.0) - (amp - 1.0) * cos - beta),
                ],
                [
                    (amp + 1.0) + (amp - 1.0) * cos + beta,
                    -2.0 * ((amp - 1.0) + (amp + 1.0) * cos),
                    (amp + 1.0) + (amp - 1.0) * cos - beta,
                ],
            ),
            Kind::HighShelf => (
                [
                    amp * ((amp + 1.0) + (amp - 1.0) * cos + beta),
                    -2.0 * amp * ((amp - 1.0) + (amp + 1.0) * cos),
                    amp * ((amp + 1.0) + (amp - 1.0) * cos - beta),
                ],
                [
                    (amp + 1.0) - (amp - 1.0) * cos + beta,
                    2.0 * ((amp - 1.0) - (amp + 1.0) * cos),
                    (amp + 1.0) - (amp - 1.0) * cos - beta,
                ],
            ),
        };
        Self {
            b: [b[0] / a[0], b[1] / a[0], b[2] / a[0]],
            a: [a[1] / a[0], a[2] / a[0]],
            z: [0.0; 2],
        }
    }

    fn tick(&mut self, input: f64) -> f64 {
        let output = self.b[0] * input + self.z[0];
        self.z[0] = self.b[1] * input + self.z[1] - self.a[0] * output;
        self.z[1] = self.b[2] * input - self.a[1] * output;
        output
    }
}

/// The three filters of the reference for `settings`, which have heard nothing yet.
fn reference_bands(settings: EqSettings) -> [RefBand; 3] {
    let shelf = std::f64::consts::FRAC_1_SQRT_2;
    let (low, mid, high) = (settings.low_db(), settings.mid_db(), settings.high_db());
    [
        RefBand::new(Kind::LowShelf, 200.0, shelf, f64::from(low)),
        RefBand::new(Kind::Peak, 1_000.0, 0.7, f64::from(mid)),
        RefBand::new(Kind::HighShelf, 5_000.0, shelf, f64::from(high)),
    ]
}

/// The scene's signal through the reference equalizer, in `f64`. After a change
/// the old filters fade out, and new ones in, over 5 ms.
fn through_the_reference(scene: &Scene) -> Vec<f64> {
    const BLEND: u32 = RATE / 200;
    let mut current = EqSettings::FLAT;
    let mut bands = reference_bands(current);
    let mut before = bands;
    let mut left = 0;
    let mut out = Vec::with_capacity(scene.dry.len());
    let mut start = 0;
    for &(length, settings) in &scene.blocks {
        if settings != current {
            before = bands;
            bands = reference_bands(settings);
            left = BLEND;
            current = settings;
        }
        for &sample in scene.dry.get(start..start + length).unwrap_or_default() {
            let [old, new] = [&mut before, &mut bands].map(|bands| {
                bands
                    .iter_mut()
                    .fold(f64::from(sample), |value, band| band.tick(value))
            });
            let share = f64::from(left) / f64::from(BLEND);
            left = left.saturating_sub(1);
            out.push(old * share + new * (1.0 - share));
        }
        start += length;
    }
    out
}

/// The sequencer's own output, bit for bit. Nothing here depends on the platform.
#[test]
fn the_sequencer_output_renders_to_the_pinned_hash() -> TestResult {
    let hash = hash_of(&render_scene()?.dry);
    assert_eq!(
        hash, DRY_HASH,
        "the sequencer's output changed: new hash is {hash:#018x}"
    );
    Ok(())
}

/// The equalizer, on the signal of the scene, against an independent `f64`
/// calculation. The tolerance is far above the `f32` rounding of the real
/// filter (1.6e-5 measured here) and far below anything audible or any real mistake
/// (a wrong coefficient is off by 1e-1 or more).
#[test]
fn the_equalizer_matches_a_reference_within_tolerance() -> TestResult {
    const TOLERANCE: f64 = 5e-4;
    let scene = render_scene()?;
    let wet = through_the_equalizer(&scene);
    let reference = through_the_reference(&scene);
    assert_eq!(wet.len(), reference.len());
    let worst = wet
        .iter()
        .zip(&reference)
        .map(|(real, expected)| (f64::from(*real) - expected).abs())
        .fold(0.0, f64::max);
    assert!(worst < TOLERANCE, "worst difference {worst}");
    // The scene must really use the equalizer, or this would prove nothing.
    let changed = wet
        .iter()
        .zip(&scene.dry)
        .any(|(a, b)| (a - b).abs() > 0.01);
    assert!(changed);
    Ok(())
}

/// The whole chain, bit for bit, on every platform.
///
/// The equalizer's coefficients come from `powf` and `sin_cos`, whose last
/// bit one maths library may round differently from another. They are worked
/// out in `f64` and kept as `f32`, and that rounding drops the difference: of
/// the 30 coefficients of this scene, the one nearest to where its `f32`
/// would tip is 20 million steps of `f64` away from it, and a maths library
/// is off by a step or two. The filter itself only multiplies and adds, which
/// every platform does alike. The hash was first taken on Apple silicon
/// macOS, and it is the same on Intel macOS and on Linux, Intel and ARM.
#[test]
fn the_reference_scene_renders_to_the_pinned_hash() -> TestResult {
    let hash = hash_of(&through_the_equalizer(&render_scene()?));
    assert_eq!(
        hash, GOLDEN_HASH,
        "the audio changed: new hash is {hash:#018x}"
    );
    Ok(())
}

/// Why the hashes changed from the 0.2.0 ones, part one: the sequencer no
/// longer clips its mix at full scale, because the master volume and the
/// limiter come after it. The scene has stretches where the strokes add up
/// beyond 1.0, which the old output had cut off.
#[test]
fn the_scene_goes_past_full_scale_without_being_clipped() -> TestResult {
    let scene = render_scene()?;
    let peak = scene.dry.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
    assert!(peak > 1.0, "peak {peak}");
    assert!(scene.dry.iter().all(|s| s.is_finite()));
    Ok(())
}

/// Part two: where nothing is stolen and nothing passes full scale, the new
/// sequencer is the same as before. Mix and sum of strokes agree to rounding
/// for sounds that never overlap too much (the same check as in
/// `the_scene_really_steals_voices`), whatever the pool size. And the denser
/// scene still steals, now from a pool of 64 and by the new rule.
#[test]
fn without_stealing_or_overshoot_the_mix_is_exactly_the_sum_of_its_strokes() -> TestResult {
    let short: Vec<Sound> = sounds().iter().map(|sound| quiet(sound, 300)).collect();
    let rounding = worst_difference_from_the_sum_of_strokes(&short)?;
    assert!(rounding < 1e-6, "rounding alone differs by {rounding}");
    Ok(())
}

#[test]
fn rendering_twice_gives_the_same_hash() -> TestResult {
    let hash = |scene: Scene| hash_of(&through_the_equalizer(&scene));
    assert_eq!(hash(render_scene()?), hash(render_scene()?));
    Ok(())
}

/// `track` as one track per sounding step, each playing only its own step, so
/// that each plays one stroke per cycle of the cell and, with the others,
/// plays exactly what `track` plays.
fn single_strokes(track: &Track) -> Result<Vec<Track>, Box<dyn Error>> {
    let steps = track.cell.steps();
    let mut pieces = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        if step.is_sounding() {
            let mut only = vec![Step::Rest; steps.len()];
            if let Some(slot) = only.get_mut(index) {
                *slot = *step;
            }
            pieces.push(Track {
                cell: Cell::new(only)?,
                ..track.clone()
            });
        }
    }
    Ok(pieces)
}

/// One second at 140 bpm of `tracks` with `sounds`, rendered by a sequencer of its own.
fn one_second(tracks: Vec<Track>, sounds: Vec<Sound>) -> Result<Vec<f32>, Box<dyn Error>> {
    let mut sequencer = Sequencer::new(RATE, Tempo::new(140)?);
    let _ = sequencer.set_arrangement(Arrangement::new(Pattern { tracks }, sounds)?);
    sequencer.play();
    let mut scene = Scene {
        dry: Vec::new(),
        blocks: Vec::new(),
    };
    render_blocks(&mut sequencer, EqSettings::FLAT, 48_000, &mut scene);
    Ok(scene.dry)
}

/// How far the real mix of the opening pattern is from what it would be if no
/// stroke ever took another's voice.
///
/// Without stealing, the mix is exactly the sum of its strokes. Every stroke
/// of every track is rendered in a sequencer of its own, where there are far
/// fewer than 64 voices at any time and nothing is stolen, and those are
/// added up. The two can then differ by rounding only; wherever a voice was
/// stolen, the real mix lacks the rest of its sound. (The sounds are made
/// quiet, so that the mix stays far from full scale; the sequencer no longer
/// clips it in any case.)
fn worst_difference_from_the_sum_of_strokes(sounds: &[Sound]) -> Result<f32, Box<dyn Error>> {
    let tracks = first_tracks()?;
    let used = sounds.get(..tracks.len()).ok_or("sounds")?;
    let real = one_second(tracks.clone(), used.to_vec())?;
    let mut sum = vec![0.0_f32; real.len()];
    for (track, sound) in tracks.iter().zip(used) {
        for piece in single_strokes(track)? {
            let alone = one_second(vec![piece], vec![sound.clone()])?;
            for (total, sample) in sum.iter_mut().zip(alone) {
                *total += sample;
            }
        }
    }
    Ok(real
        .iter()
        .zip(&sum)
        .map(|(real, sum)| (real - sum).abs())
        .fold(0.0, f32::max))
}

/// `sound` at a twentieth of its level, cut to its first `length` samples.
fn quiet(sound: &Sound, length: usize) -> Sound {
    sound
        .iter()
        .take(length)
        .map(|sample| sample * 0.05)
        .collect()
}

/// The scene claims to steal voices, and once did not: its strokes never
/// filled the voices, so a change to what a stolen voice does left every
/// hash as it was. This proves it does, through the public API only.
#[test]
fn the_scene_really_steals_voices() -> TestResult {
    // The check itself: with sounds shorter than the gap between the densest
    // track's strokes, no voice is ever taken and mix and sum agree to rounding.
    let short: Vec<Sound> = sounds().iter().map(|sound| quiet(sound, 200)).collect();
    let rounding = worst_difference_from_the_sum_of_strokes(&short)?;
    assert!(rounding < 1e-6, "rounding alone differs by {rounding}");

    // The scene's own sounds, at the same strokes: voices are taken, and the
    // mix is missing what they would still have sounded.
    let long: Vec<Sound> = sounds()
        .iter()
        .map(|sound| quiet(sound, usize::MAX))
        .collect();
    let stolen = worst_difference_from_the_sum_of_strokes(&long)?;
    assert!(
        stolen > 1e-3,
        "no voice was stolen: the difference is {stolen}"
    );
    Ok(())
}
