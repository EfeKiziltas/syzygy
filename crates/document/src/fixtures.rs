//! Small patterns for tests of editing, playback and storage. Only tests of
//! the actual starter groove should depend on its instruments and rhythm.

use crate::instrument::{MadeInstrument, MadeSound, Name, NameError, Tint};
use crate::model::{Model, StepChoice, StripChoice, TrackRow};
use syzygy_audio::{Cymbal, Design};
use syzygy_engine::{Instrument, PercussionKey, Tempo};

/// Each call creates fresh row IDs, even for two identical tracks.
///
/// # Panics
///
/// Fails the test that calls it when a cell cannot be read.
#[must_use]
#[track_caller]
pub fn sixteenths(tracks: &[(Instrument, &str)]) -> Model {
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
        swing: syzygy_engine::Swing::Straight,
        master: StripChoice::default(),
    }
}

/// A required row. A missing track fails the test instead of skipping its checks.
///
/// # Errors
///
/// When there is no track at `index`.
pub fn row(model: &Model, index: usize) -> Result<&TrackRow, &'static str> {
    model.rows.get(index).ok_or("row missing")
}

/// A required row, to change.
///
/// # Errors
///
/// When there is no track at `index`.
pub fn row_mut(model: &mut Model, index: usize) -> Result<&mut TrackRow, &'static str> {
    model.rows.get_mut(index).ok_or("row missing")
}

/// One required knob, before the editor or writer limits its value.
///
/// # Errors
///
/// When the design has no such knob.
pub fn knob<'a>(design: &'a mut Design, id: &str) -> Result<&'a mut f64, &'static str> {
    let knob = design
        .knobs()
        .into_iter()
        .find(|knob| knob.id == id)
        .ok_or("knob missing")?;
    Ok(knob.value)
}

/// Four distinct rows with neutral strips. The 5, 4, 4 and 3 steps span
/// 60 sixteenths (15 beats), short enough for repeated WAV exports.
#[must_use]
pub fn four_tracks() -> Model {
    sixteenths(&[
        (Instrument::Ride, "X..x."),
        (Instrument::HiHat, "X..."),
        (Instrument::Snare, "..X."),
        (Instrument::Kick, "X.."),
    ])
}

/// The first row of [`four_tracks`] and the row at `other` share one editable ride.
///
/// # Errors
///
/// When the ride could not be made or the other row is missing.
pub fn shared_ride(other: usize) -> Result<Model, &'static str> {
    let mut model = four_tracks();
    model.make_instrument(0, &|_| false);
    let ride = model.made_of(0).ok_or("no Ride")?;
    row_mut(&mut model, other)?.set_instrument(ride);
    Ok(model)
}

/// Same notes and sound, separate identities. Swapping the first two
/// rows should be undoable even though the pattern sounds unchanged.
#[must_use]
pub fn twins() -> Model {
    sixteenths(&[
        (Instrument::Kick, "X..."),
        (Instrument::Kick, "X..."),
        (Instrument::Snare, "..X."),
        (Instrument::HiHat, "X.x."),
    ])
}

/// An instrument that is not in the kit, short enough to be made quickly.
///
/// # Errors
///
/// When its name is not a [`Name`], which it is.
pub fn shaker() -> Result<MadeInstrument, NameError> {
    Ok(MadeInstrument {
        name: Name::new("Shaker")?,
        tint: Tint::Sand,
        sounds: MadeSound {
            key: PercussionKey::new(70).unwrap_or(Instrument::HiHat.key()),
            articulation: None,
            name: Name::new("Dry")?,
            use_preset_name: false,
            design: Design::Cymbal(Cymbal {
                seconds: 0.12,
                brightness: 0.75,
                stick: 0.1,
                ping: 0.0,
                wash: 1.0,
                ring: 0.0,
                body: 0.0,
                level: 0.6,
            }),
            file: None,
        }
        .into(),
    })
}
