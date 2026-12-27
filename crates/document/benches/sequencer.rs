//! Benchmarks for sound preparation and the audio path.

use std::error::Error;
use std::hint::black_box;
use std::io::Cursor;

use criterion::{Criterion, criterion_group, criterion_main};
use syzygy_audio::{
    Arrangement, Cymbal, Design, EqSettings, Equalizer, Sequencer, Sound, SoundSet, StripSettings,
    decode_wav,
};
use syzygy_document::instrument::kit::Kit;
use syzygy_engine::{Cell, Instrument, Pattern, Step, StepDuration, Tempo, Track};

const RATE: u32 = 48_000;
/// A typical size for one audio callback.
const BLOCK: usize = 512;

/// `count` tracks of busy sixteenth notes, each with a real synthesised sound.
fn arrangement(count: usize) -> Result<Arrangement, Box<dyn Error>> {
    let cells = [
        "Xxgx", "..X.x...", "xgx", "X.xxg", "Xg.x", "x.X.x.g", "X.x.x.x.", "Xxg.",
    ];
    let mut tracks = Vec::new();
    let mut sounds: Vec<SoundSet> = Vec::new();
    // Cells and sounds repeat when there are more tracks than of either.
    let parts = cells
        .iter()
        .cycle()
        .zip(Instrument::ALL.into_iter().cycle());
    for (cell, start) in parts.take(count) {
        tracks.push(Track {
            part: start.into(),
            cell: cell.parse::<Cell>()?,
            step: StepDuration::SIXTEENTH,
        });
        sounds.push(Kit::shipped().start(start).sounds(RATE));
    }
    Ok(Arrangement::new(Pattern { tracks }, sounds)?)
}

/// Renders one second of audio in buffers as long as `out`, and a shorter
/// last one where a second is not a whole number of them.
fn render_one_second(sequencer: &mut Sequencer, out: &mut [f32]) {
    let mut left = RATE as usize;
    while left > 0 {
        let frames = left.min(out.len()).max(1);
        sequencer.render(black_box(out.get_mut(..frames).unwrap_or_default()));
        left = left.saturating_sub(frames);
    }
}

/// Sixteen tracks of 128th notes, with a strip on each. Nearly every
/// stroke takes the voice of a sound that is already ringing.
fn crowd(
    strip: StripSettings,
    step: impl Fn(u16) -> Option<StepDuration>,
    prepare: impl Fn(Instrument) -> SoundSet,
) -> Result<Arrangement, Box<dyn Error>> {
    let mut tracks = Vec::new();
    for (index, start) in (0..16).zip(Instrument::ALL.into_iter().cycle()) {
        let track = Track {
            part: start.into(),
            cell: "Xxgx".parse::<Cell>()?,
            step: step(index).ok_or("no such step")?,
        };
        tracks.push((track, prepare(start)));
    }
    Ok(Arrangement::from_tracks(tracks)?.with_strips(vec![strip; 16]))
}

/// Keep every voice busy for a second, even for the shortest hat.
fn loop_accent(sounds: &SoundSet) -> SoundSet {
    let long: Sound = sounds
        .of(Step::Accent)
        .iter()
        .copied()
        .cycle()
        .take(RATE as usize)
        .collect();
    long.into()
}

/// A one-second stereo 16-bit WAV file at 44.1 kHz.
fn wav_file() -> Result<Vec<u8>, Box<dyn Error>> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 44_100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut bytes = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut bytes, spec)?;
    for frame in 0..44_100_i32 {
        let value = i16::try_from((frame * 37) % 20_000 - 10_000)?;
        writer.write_sample(value)?;
        writer.write_sample(value / 2)?;
    }
    writer.finalize()?;
    Ok(bytes.into_inner())
}

fn benches(criterion: &mut Criterion) -> Result<(), Box<dyn Error>> {
    // Both banks of tones have an attack that ends long before the sound does.
    let cymbal = Design::Cymbal(Cymbal {
        seconds: 2.0,
        ping: 0.4,
        ring: 0.3,
        brightness: 0.5,
        stick: 0.8,
        wash: 0.4,
        body: 0.0,
        level: 0.95,
    });
    criterion.bench_function("prepare_cymbal_2s_three_strengths", |bencher| {
        bencher.iter(|| black_box(cymbal).sounds(RATE));
    });
    let ride = Kit::shipped().start(Instrument::Ride);
    criterion.bench_function("prepare_kit_ride_three_strengths", |bencher| {
        bencher.iter(|| black_box(ride).sounds(RATE));
    });

    for count in [4, 16] {
        let mut sequencer = Sequencer::new(RATE, Tempo::new(120)?);
        let _ = sequencer.set_arrangement(arrangement(count)?);
        sequencer.play();
        let mut out = vec![0.0_f32; BLOCK];
        criterion.bench_function(&format!("sequencer_render_1s_{count}_tracks"), |bencher| {
            bencher.iter(|| render_one_second(&mut sequencer, &mut out));
        });
    }

    // Every track has a volume and an equalizer in force: the busiest the mixer gets.
    let strip = StripSettings::new(0.8, EqSettings::new(6.0, -4.0, 3.0));
    let mut sequencer = Sequencer::new(RATE, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(arrangement(16)?.with_strips(vec![strip; 16]));
    sequencer.play();
    let mut out = vec![0.0_f32; BLOCK];
    criterion.bench_function("sequencer_render_1s_16_tracks_with_strips", |bencher| {
        bencher.iter(|| render_one_second(&mut sequencer, &mut out));
    });

    // Every track strikes on the same frames, at 200 beats a minute: the
    // mixer has few places to stop at.
    let step = StepDuration::new(1, 32)?;
    let kit = |instrument| Kit::shipped().start(instrument).sounds(RATE);
    let long = |instrument| loop_accent(&kit(instrument));
    let together = crowd(strip, |_| Some(step), long)?;
    // Every track has a tempo of its own, from 385 to 400 beats a minute, so
    // hardly two strokes share a frame: the mixer stops at nearly every one.
    let master = Tempo::new(400)?;
    let own = |index: u16| step.at_tempo(Tempo::new(385 + index).ok()?, master);
    let staggered = crowd(strip, own, long)?;
    // At these speeds the next hit arrives within the first 20 ms.
    // Keep the kit's three strengths and rotating attacks as well.
    let staggered_kit = crowd(strip, own, kit)?;
    for (name, tempo, arrangement) in [
        ("crowded", Tempo::new(200)?, together),
        ("staggered", master, staggered),
        ("staggered_kit", master, staggered_kit),
    ] {
        for buffer in [64, BLOCK] {
            let mut sequencer = Sequencer::new(RATE, tempo);
            let _ = sequencer.set_arrangement(arrangement.clone());
            sequencer.play();
            let mut out = vec![0.0_f32; buffer];
            let name = format!("sequencer_render_1s_16_{name}_tracks_in_buffers_of_{buffer}");
            criterion.bench_function(&name, |bencher| {
                bencher.iter(|| render_one_second(&mut sequencer, &mut out));
            });
        }
    }

    let mut equalizer = Equalizer::new(RATE);
    equalizer.set(EqSettings::new(6.0, -4.0, 3.0));
    let mut samples = vec![0.25_f32; RATE as usize];
    criterion.bench_function("equalizer_process_1s", |bencher| {
        bencher.iter(|| equalizer.process(black_box(&mut samples)));
    });

    let wav = wav_file()?;
    criterion.bench_function("decode_wav_1s_stereo_44k_to_48k", |bencher| {
        bencher.iter(|| decode_wav(black_box(&wav), RATE));
    });
    Ok(())
}

fn run(criterion: &mut Criterion) {
    if let Err(error) = benches(criterion) {
        eprintln!("benchmark setup failed: {error}");
    }
}

criterion_group!(group, run);
criterion_main!(group);
