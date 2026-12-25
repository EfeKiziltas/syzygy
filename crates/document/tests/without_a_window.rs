//! A saved pattern is all that is needed to hear it: this opens one and exports it
//! as a program without a window would, with only what the crate offers to others.

use std::error::Error;

use syzygy_document::arrangement::{Snapshot, Which, arrange};
use syzygy_document::exports::{EXPORT_SAMPLE_RATE, MidiFile, OverviewFile, WavFile};
use syzygy_document::files::write_atomically_with;
use syzygy_document::model::{Model, SoundChoice};
use syzygy_document::sound_library::SoundLibrary;
use syzygy_document::storage;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn a_saved_pattern_is_exported() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("groove.json");
    storage::save(&file, &Model::default())?;

    let model = storage::load(&file)?;
    let mut midi = Vec::new();
    MidiFile::of(&model)?.write(&mut midi)?;
    assert!(midi.starts_with(b"MThd"));

    let mut svg = Vec::new();
    OverviewFile::of(&model, "Groove".to_owned())?.write(&mut svg)?;
    assert!(String::from_utf8(svg)?.contains("<title>Groove</title>"));

    let wav = folder.path().join("groove.wav");
    let sounds = &mut SoundLibrary::new();
    let file = WavFile::of(&model, sounds)?;
    write_atomically_with(&wav, |out| file.write(out).map_err(std::io::Error::other))?;
    let mut written = hound::WavReader::open(&wav)?;
    assert_eq!(written.spec().sample_rate, EXPORT_SAMPLE_RATE);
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
        EXPORT_SAMPLE_RATE,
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
