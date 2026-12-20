//! A regression lock for the audio path.
//!
//! One fixed arrangement is rendered through the sequencer and the equalizer,
//! and a hash of every output sample is compared with a pinned value. Any
//! change that alters the sound by even one bit makes this test fail, so a
//! speed-up that keeps it green is proven not to change the audio.
//!
//! The scene exercises: several tracks, mixed step durations including a
//! tuplet, all three dynamics, voice stealing, a tempo change, an arrangement
//! swap in the middle of the sound, and the equalizer both off and on.

use std::error::Error;
use std::sync::Arc;

use drumapp_audio::{Arrangement, EqSettings, Equalizer, Sequencer, Sound};
use drumapp_engine::{Cell, Instrument, Pattern, StepDuration, Tempo, Track};

type TestResult = Result<(), Box<dyn Error>>;

/// The sample rate of the scene, in Hz.
const RATE: u32 = 48_000;

/// The hash of the reference scene. Only change it on purpose, and say why.
const GOLDEN_HASH: u64 = 0xf141_5c52_6b85_3b10;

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

fn track(instrument: Instrument, cell: &str, step: StepDuration) -> Result<Track, Box<dyn Error>> {
    Ok(Track {
        instrument,
        cell: cell.parse::<Cell>()?,
        step,
    })
}

/// The four-track opening pattern, with all three dynamics and a 5-over-4 tuplet.
fn first_arrangement(sounds: &[Sound]) -> Result<Arrangement, Box<dyn Error>> {
    let pattern = Pattern {
        tracks: vec![
            track(Instrument::Kick, "X.xg", StepDuration::SIXTEENTH)?,
            track(Instrument::Snare, "..Xg.x..", StepDuration::EIGHTH)?,
            track(Instrument::HiHat, "xgx", StepDuration::EIGHTH_TRIPLET)?,
            track(Instrument::RideBell, "Xx.gx", StepDuration::tuplet(5, 4)?)?,
        ],
    };
    Ok(Arrangement::new(
        pattern,
        sounds.get(..4).ok_or("sounds")?.to_vec(),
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

/// Renders `frames` in blocks of different sizes, like a real device would ask.
fn render_blocks(
    sequencer: &mut Sequencer,
    equalizer: &mut Equalizer,
    frames: usize,
    hash: &mut u64,
) {
    const BLOCKS: [usize; 4] = [480, 333, 1024, 77];
    let mut done = 0;
    for block in BLOCKS.iter().cycle() {
        if done >= frames {
            break;
        }
        let length = (*block).min(frames - done);
        let mut out = vec![0.0; length];
        sequencer.render(&mut out);
        equalizer.process(&mut out);
        fnv1a(hash, &out);
        done += length;
    }
}

/// Renders the whole scene and returns the hash of its output.
fn scene_hash() -> Result<u64, Box<dyn Error>> {
    // The long sounds make strokes overlap, so voices are stolen.
    let sounds = [
        test_sound(9_000, 31),
        test_sound(14_000, 17),
        test_sound(6_000, 53),
        test_sound(20_000, 7),
        test_sound(11_000, 41),
    ];
    let mut sequencer = Sequencer::new(RATE, Tempo::new(140)?);
    let mut equalizer = Equalizer::new(RATE);
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;

    let _ = sequencer.set_arrangement(first_arrangement(&sounds)?);
    sequencer.play();
    // One second with the equalizer off.
    render_blocks(&mut sequencer, &mut equalizer, 48_000, &mut hash);

    // A tempo change in the middle of the sound.
    sequencer.set_tempo(Tempo::new(173)?);
    render_blocks(&mut sequencer, &mut equalizer, 24_000, &mut hash);

    // An arrangement swap: two tracks keep their buffers and ring on.
    let _ = sequencer.set_arrangement(second_arrangement(&sounds)?);
    render_blocks(&mut sequencer, &mut equalizer, 24_000, &mut hash);

    // The equalizer on, then changed while sound plays.
    equalizer.set(EqSettings::new(6.0, -4.0, 3.0));
    render_blocks(&mut sequencer, &mut equalizer, 36_000, &mut hash);
    equalizer.set(EqSettings::new(-12.0, 9.0, 12.0));
    render_blocks(&mut sequencer, &mut equalizer, 12_000, &mut hash);

    // Back to flat, then stopped so the tails ring out.
    equalizer.set(EqSettings::FLAT);
    render_blocks(&mut sequencer, &mut equalizer, 12_000, &mut hash);
    sequencer.stop();
    render_blocks(&mut sequencer, &mut equalizer, 24_000, &mut hash);
    Ok(hash)
}

#[test]
fn the_reference_scene_renders_to_the_pinned_hash() -> TestResult {
    let hash = scene_hash()?;
    assert_eq!(
        hash, GOLDEN_HASH,
        "the audio changed: new hash is {hash:#018x}"
    );
    Ok(())
}

#[test]
fn rendering_twice_gives_the_same_hash() -> TestResult {
    assert_eq!(scene_hash()?, scene_hash()?);
    Ok(())
}
