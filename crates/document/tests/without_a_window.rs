//! A saved pattern is all that is needed to hear it: this opens one and exports it
//! as a program without a window would, with only what the crate offers to others.

use std::error::Error;

use syzygy_document::arrangement::{Snapshot, Which, arrange};
use syzygy_document::model::{Model, SoundChoice};
use syzygy_document::sound_library::SoundLibrary;
use syzygy_document::storage;
use syzygy_export::{export_span, write_midi, write_wav};

type TestResult = Result<(), Box<dyn Error>>;

const RATE: u32 = 48_000;

#[test]
fn a_saved_pattern_is_exported() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("groove.json");
    storage::save(&file, &Model::default())?;

    let model = storage::load(&file)?;
    let span = export_span(&model.pattern());
    let mut midi = Vec::new();
    write_midi(&mut midi, &model.audible_pattern(), model.bpm, span)?;
    assert!(midi.starts_with(b"MThd"));

    let (arrangement, problems) = arrange(
        &Snapshot::of(&model),
        &mut SoundLibrary::new(),
        RATE,
        Which::HeardTracks,
    );
    assert_eq!(problems, []);
    let wav = folder.path().join("groove.wav");
    let master = model.master.to_settings();
    let mut out = std::fs::File::create(&wav)?;
    write_wav(&mut out, &arrangement, model.bpm, span, RATE, master)?;
    let mut written = hound::WavReader::open(&wav)?;
    assert_eq!(written.spec().sample_rate, RATE);
    let mut loudest = 0;
    for sample in written.samples::<i32>() {
        loudest = loudest.max(sample?.unsigned_abs());
    }
    assert!(loudest > 1_000, "{loudest}");
    Ok(())
}

#[test]
fn a_sound_file_that_is_gone_is_told_once_and_something_else_plays() -> TestResult {
    let folder = tempfile::tempdir()?;
    let gone = folder.path().join("gone.wav");
    let mut model = Model::default();
    for track in 0..2 {
        model.set_sound(track, SoundChoice::Custom(gone.clone()));
    }
    let (arrangement, problems) = arrange(
        &Snapshot::of(&model),
        &mut SoundLibrary::new(),
        RATE,
        Which::EveryTrack,
    );
    assert_eq!(problems.len(), 1);
    let problem = problems.first().ok_or("no problem")?;
    assert_eq!(problem.file.as_ref(), Some(&gone));
    assert!(problem.text.contains("gone.wav"), "{}", problem.text);
    for track in 0..model.rows.len() {
        assert!(arrangement.sound(track).ok_or("no sound")?.frames() > 0);
    }
    Ok(())
}
