//! Benchmarks for the audio path: sequencer, channel strips, equalizer and WAV decoding.

use std::error::Error;
use std::hint::black_box;
use std::io::Cursor;

use criterion::{Criterion, criterion_group, criterion_main};
use syzygy_audio::{
    Arrangement, EqSettings, Equalizer, Sequencer, Sound, StripSettings, decode_wav, synthesise,
};
use syzygy_engine::{Cell, Instrument, Pattern, StepDuration, Tempo, Track};

const RATE: u32 = 48_000;
/// A typical size for one audio callback.
const BLOCK: usize = 512;

/// `count` tracks of busy sixteenth notes, each with a real synthesised sound.
fn arrangement(count: usize) -> Result<Arrangement, Box<dyn Error>> {
    let cells = [
        "Xxgx", "..X.x...", "xgx", "X.xxg", "Xg.x", "x.X.x.g", "X.x.x.x.", "Xxg.",
    ];
    let mut tracks = Vec::new();
    let mut sounds: Vec<Sound> = Vec::new();
    // Cells and instruments repeat when there are more tracks than of either.
    let parts = cells.iter().cycle().zip(Instrument::ALL.iter().cycle());
    for ((cell, instrument), variant) in parts.zip((0..3).cycle()).take(count) {
        tracks.push(Track {
            instrument: *instrument,
            cell: cell.parse::<Cell>()?,
            step: StepDuration::SIXTEENTH,
        });
        sounds.push(synthesise(*instrument, variant, RATE).into());
    }
    Ok(Arrangement::new(Pattern { tracks }, sounds)?)
}

/// Renders one second of audio in device-sized blocks.
fn render_one_second(sequencer: &mut Sequencer, out: &mut [f32]) {
    for _ in 0..(RATE as usize / BLOCK) {
        sequencer.render(black_box(&mut *out));
    }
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

    // Sixteen tracks of 128th notes at 200 beats a minute, with long sounds
    // and every strip in force: the voices run out at once, so nearly every
    // stroke takes the voice of a sound that is ringing.
    let mut tracks = Vec::new();
    for (instrument, variant) in Instrument::ALL.iter().cycle().zip((0..3).cycle()).take(16) {
        let track = Track {
            instrument: *instrument,
            cell: "Xxgx".parse::<Cell>()?,
            step: StepDuration::new(1, 32)?,
        };
        let long: Sound = synthesise(*instrument, variant, RATE)
            .into_iter()
            .cycle()
            .take(RATE as usize)
            .collect();
        tracks.push((track, long));
    }
    let mut sequencer = Sequencer::new(RATE, Tempo::new(200)?);
    let _ =
        sequencer.set_arrangement(Arrangement::from_tracks(tracks)?.with_strips(vec![strip; 16]));
    sequencer.play();
    for buffer in [64, BLOCK] {
        let mut out = vec![0.0_f32; buffer];
        let name = format!("sequencer_render_1s_16_crowded_tracks_in_buffers_of_{buffer}");
        criterion.bench_function(&name, |bencher| {
            bencher.iter(|| {
                for _ in 0..(RATE as usize / buffer) {
                    sequencer.render(black_box(&mut out));
                }
            });
        });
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
