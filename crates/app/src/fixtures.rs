//! Small patterns for tests of editing, playback and storage. Only tests of
//! the actual starter groove should depend on its instruments and rhythm.

use crate::model::{Model, StepChoice, StripChoice, TrackRow};
use syzygy_engine::{Instrument, Tempo};

/// Each call creates fresh row IDs, even for two identical tracks.
pub(crate) fn sixteenths(tracks: &[(Instrument, &str)]) -> Model {
    let rows = tracks
        .iter()
        .map(|&(instrument, cell)| {
            TrackRow::from_notation(instrument, cell, StepChoice::Sixteenth)
                .expect("valid sixteenths in the test pattern")
        })
        .collect();
    Model {
        rows,
        bpm: Tempo::clamped(100),
        master: StripChoice::default(),
    }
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
