//! Small patterns for tests of editing, playback and storage. Only tests of
//! the actual starter groove should depend on its instruments and rhythm.

use crate::model::{Model, StepChoice, StripChoice, TrackRow};
use syzygy_engine::{Instrument, Tempo};

/// Each call creates fresh row IDs, even for two identical tracks.
#[track_caller]
pub(crate) fn sixteenths(tracks: &[(Instrument, &str)]) -> Model {
    let rows: Vec<_> = tracks
        .iter()
        .filter_map(|&(instrument, cell)| {
            TrackRow::from_notation(instrument, cell, StepChoice::Sixteenth)
        })
        .collect();
    assert_eq!(
        rows.len(),
        tracks.len(),
        "invalid test notation in {tracks:?}"
    );
    Model {
        rows,
        bpm: Tempo::clamped(100),
        master: StripChoice::default(),
    }
}

/// A required row. A missing track fails the test instead of skipping its checks.
pub(crate) fn row(model: &Model, index: usize) -> Result<&TrackRow, &'static str> {
    model.rows.get(index).ok_or("row missing")
}

pub(crate) fn row_mut(model: &mut Model, index: usize) -> Result<&mut TrackRow, &'static str> {
    model.rows.get_mut(index).ok_or("row missing")
}

/// Four distinct rows with neutral strips. The 5, 4, 4 and 3 steps span
/// 60 sixteenths (15 beats), short enough for repeated WAV exports.
pub(crate) fn four_tracks() -> Model {
    sixteenths(&[
        (Instrument::Ride, "X..x."),
        (Instrument::HiHat, "X..."),
        (Instrument::Snare, "..X."),
        (Instrument::Kick, "X.."),
    ])
}

/// Same notes and sound, separate identities. Swapping the first two
/// rows should be undoable even though the pattern sounds unchanged.
pub(crate) fn twins() -> Model {
    sixteenths(&[
        (Instrument::Kick, "X..."),
        (Instrument::Kick, "X..."),
        (Instrument::Snare, "..X."),
        (Instrument::HiHat, "X.x."),
    ])
}
