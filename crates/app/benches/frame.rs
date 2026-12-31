//! Benchmarks for the work the window does on every frame, apart from drawing.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use syzygy_document::model::{
    Model, Position, SoundChoice, TrackTiming, realignment_text, seconds_until_visible_change,
};
use syzygy_document::sound_library::SoundLibrary;
use syzygy_engine::{BeatsPerBar, Swing, SwingAmount};

fn benches(criterion: &mut Criterion) {
    let model = Model::default();
    let position = black_box(Position::steady(1.7));

    // Change detection builds the pattern before and after every frame.
    criterion.bench_function("model_pattern", |bencher| {
        bencher.iter(|| black_box(&model).pattern());
    });
    // The top bar's realignment sentence, which needs the pattern's cycle.
    let pattern = model.pattern();
    criterion.bench_function("realignment_text", |bencher| {
        bencher.iter(|| realignment_text(black_box(&pattern), BeatsPerBar::FOUR));
    });
    // The sound choices are cloned to notice a changed sound.
    criterion.bench_function("sound_choices_clone", |bencher| {
        bencher.iter(|| {
            black_box(&model)
                .rows
                .iter()
                .map(|row| row.sound.clone())
                .collect::<Vec<SoundChoice>>()
        });
    });
    // Copying and comparing the whole of an unchanged model.
    criterion.bench_function("model_clone_and_compare", |bencher| {
        bencher.iter(|| {
            let before = black_box(&model).clone();
            before == *black_box(&model)
        });
    });
    // While playing: the playhead of every row and the time to the next draw.
    criterion.bench_function("playhead_all_rows", |bencher| {
        bencher.iter(|| {
            model
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| position.playhead_step(index, row))
                .sum::<usize>()
        });
    });
    criterion.bench_function("seconds_until_visible_change", |bencher| {
        bencher.iter(|| seconds_until_visible_change(&position, &model.rows, model.bpm));
    });
    let mut swung = position;
    for (timing, row) in swung.timing.iter_mut().zip(&model.rows) {
        *timing = Some(TrackTiming {
            cell_len: row.cell.len(),
            step: row.timing(Swing::Eighth(SwingAmount::DEFAULT)),
            tempo: model.bpm,
        });
    }
    criterion.bench_function("swung_playhead_all_rows", |bencher| {
        bencher.iter(|| {
            model
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| swung.playhead_step(index, row))
                .sum::<usize>()
        });
    });
    criterion.bench_function("swung_seconds_until_visible_change", |bencher| {
        bencher.iter(|| seconds_until_visible_change(&swung, &model.rows, model.bpm));
    });
    criterion.bench_function("delayed_swung_frame", |bencher| {
        let delay = std::time::Duration::from_nanos(5_333_500);
        bencher.iter(|| {
            let heard = black_box(swung).delayed(delay, model.bpm, &model.rows);
            let steps = model
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| heard.playhead_step(index, row))
                .sum::<usize>();
            (
                steps,
                seconds_until_visible_change(&heard, &model.rows, model.bpm),
            )
        });
    });
    // Looking up the sounds of every row, once they have been made.
    let mut library = SoundLibrary::new();
    for row in &model.rows {
        let _ = library.sound_for(&row.voice(), 48_000);
    }
    criterion.bench_function("sound_library_lookup_all_rows", |bencher| {
        bencher.iter(|| {
            model
                .rows
                .iter()
                .filter_map(|row| library.sound_for(&row.voice(), 48_000).ok())
                .count()
        });
    });
}

criterion_group!(group, benches);
criterion_main!(group);
