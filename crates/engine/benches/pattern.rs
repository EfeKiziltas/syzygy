//! Benchmarks for the pattern maths the UI and the exporters use.

use std::error::Error;
use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use syzygy_engine::{Beats, Cell, Instrument, Pattern, StepDuration, Track};

/// Sixteen tracks with different cell lengths and step durations.
fn sixteen_tracks() -> Result<Pattern, Box<dyn Error>> {
    let cells = [
        "X...", "....X...", "X..", "X.xx.", "Xg", "x.X.x.g", "X.......", "Xxg.", "X.x", "..X..",
        "Xg.x.g", "X.", "x..x", "X..x..X.", "g.X", "Xx.x",
    ];
    let steps = [
        StepDuration::SIXTEENTH,
        StepDuration::EIGHTH,
        StepDuration::EIGHTH_TRIPLET,
        StepDuration::QUARTER,
    ];
    let mut tracks = Vec::new();
    // Instruments and durations repeat, so every combination of lengths occurs.
    let mut instruments = Instrument::ALL.iter().cycle();
    let mut durations = steps.iter().cycle();
    for cell in cells {
        let (Some(instrument), Some(step)) = (instruments.next(), durations.next()) else {
            break;
        };
        tracks.push(Track {
            part: (*instrument).into(),
            cell: cell.parse::<Cell>()?,
            step: *step,
        });
    }
    Ok(Pattern { tracks })
}

fn benches(criterion: &mut Criterion) {
    let Ok(pattern) = sixteen_tracks() else {
        return;
    };
    criterion.bench_function("pattern_cycle_16_tracks", |bencher| {
        bencher.iter(|| black_box(&pattern).cycle());
    });
    criterion.bench_function("pattern_events_16_tracks_32_beats", |bencher| {
        bencher
            .iter(|| black_box(&pattern).events(Beats::from_integer(0), Beats::from_integer(32)));
    });
}

criterion_group!(group, benches);
criterion_main!(group);
