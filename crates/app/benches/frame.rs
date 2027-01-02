//! Benchmarks for the work the window does on every frame, apart from drawing.

use std::hint::black_box;

use criterion::Criterion;
use syzygy::transport::heard_position;
use syzygy_document::arrangement::{Snapshot, arrange};
use syzygy_document::model::{
    Model, Position, SoundChoice, TrackTiming, realignment_text, seconds_until_visible_change,
};
use syzygy_document::sound_library::SoundLibrary;
use syzygy_engine::{BeatsPerBar, Swing, SwingAmount};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut criterion = Criterion::default().configure_from_args();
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
    published_frames(&mut criterion)?;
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
    criterion.final_summary();
    Ok(())
}

fn published_frames(criterion: &mut Criterion) -> Result<(), Box<dyn std::error::Error>> {
    let mut playing = syzygy_document::fixtures::four_tracks();
    playing.bpm = syzygy_engine::Tempo::new(120)?;
    playing.swing = Swing::Eighth(SwingAmount::DEFAULT);
    playing.set_own_bpm(1, Some(syzygy_engine::Tempo::new(90)?));
    let (arrangement, problems) =
        arrange(&Snapshot::of(&playing), &mut SoundLibrary::new(), 48_000);
    assert_eq!(problems.len(), 0, "{problems:?}");
    let (player, _) = syzygy_player::timing::primed(arrangement, playing.bpm)?;
    let mut moved = playing.clone();
    moved.rows.reverse();
    for (name, model, expected) in [
        ("published_swung_frame", &playing, [2, 1, 3, 1]),
        ("published_swung_frame_after_move", &moved, [1, 3, 1, 2]),
    ] {
        // The last reading describes 47,616 audible frames. The master
        // is 8 ms short of two beats, even while the rows are moving.
        let check = heard_position(&player.playback(), model);
        assert!(!check.cached);
        let next =
            seconds_until_visible_change(&check, &model.rows, model.bpm).ok_or("no redraw")?;
        assert!((next - 0.008).abs() < 1e-6, "{next}");
        for (index, (row, step)) in model.rows.iter().zip(expected).enumerate() {
            let time = check
                .timing
                .get(index)
                .copied()
                .flatten()
                .ok_or("missing published track")?;
            assert_eq!(time.cell_len, row.cell.len());
            assert_eq!(time.step, row.timing(model.swing).resolved());
            assert_eq!(time.tempo, row.own_bpm.unwrap_or(model.bpm));
            assert_eq!(check.playhead_step(index, row), step);
        }
        criterion.bench_function(name, |bencher| {
            bencher.iter(|| {
                let model = black_box(model);
                let heard = heard_position(&black_box(&player).playback(), model);
                let steps = model
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(i, row)| heard.playhead_step(i, row))
                    .sum::<usize>();
                (
                    steps,
                    seconds_until_visible_change(&heard, &model.rows, model.bpm),
                )
            });
        });
    }
    Ok(())
}
