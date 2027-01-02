//! Tests of the files that are exported.

use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use syzygy_audio::{Cymbal, Design};
use syzygy_engine::Tempo;
use syzygy_export::{ExportError, HEADER_HEIGHT};

use super::exports::export_file;
use super::playback::Sounds;
use super::test_support::{
    Change, age, answer, calls, export, fresh_sound, harness_for, has_arrangement, quiet,
    quiet_with_host, refused_export, replace_wav, sound_text, status_text, with_sound, write_wav,
};
use super::{DrumApp, ui_tests};
use crate::audio_link::RECONNECT_INTERVAL;
use crate::fake::{self, Call, FakeHost, Queue};
use crate::host::FileRequest;
use crate::menu::{Export, MenuAction};
use syzygy::notice::Level;
use syzygy_document::arrangement::Snapshot;
use syzygy_document::exports::{EXPORT_SAMPLE_RATE, OVERVIEW_FILE_WIDTH, WavFile};
use syzygy_document::fixtures::{row, row_mut, shaker};
use syzygy_document::instrument::MadeInstrument;
use syzygy_document::model::{Model, OverviewState, SoundChoice, overview_sheet};
use syzygy_document::save_point::SavePoint;
use syzygy_document::volume::Volume;

#[test]
fn exporting_midi_writes_a_midi_file() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("groove.mid");
    let (mut app, host) = quiet_with_host();
    export(&mut app, &host, Export::Midi, &path);
    assert!(std::fs::read(&path)?.starts_with(b"MThd"));
    assert_eq!(status_text(&app)?, "Exported 15 beats to groove.mid");
    Ok(())
}

// A known ring-out keeps status text tests independent of kit tuning.
fn cymbal(seconds: f64) -> Result<Arc<MadeInstrument>, Box<dyn Error>> {
    let mut made = shaker()?;
    made.sounds.get_mut(0).design = Design::Cymbal(Cymbal {
        seconds,
        stick: 0.6,
        wash: 0.9,
        level: 1.0,
        ..Cymbal::default()
    });
    Ok(Arc::new(made))
}

#[test]
fn exporting_wav_writes_a_wav_file() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("groove.wav");
    let (mut app, host) = quiet_with_host();
    row_mut(&mut app.model, 0)?.set_instrument(cymbal(2.2)?);
    export(&mut app, &host, Export::Wav, &path);
    assert!(std::fs::read(&path)?.starts_with(b"RIFF"));
    assert_eq!(
        status_text(&app)?,
        "Exported 15 beats, plus 2.2 s to ring out, to groove.wav"
    );
    Ok(())
}

#[test]
fn exporting_wav_applies_the_master_and_track_strips() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let flat = directory.path().join("flat.wav");
    let boosted = directory.path().join("boosted.wav");
    let (mut app, host) = quiet_with_host();
    let wav = |app: &mut DrumApp, path: &Path| {
        export(app, &host, Export::Wav, path);
    };
    let original = row(&app.model, 0)?.strip;
    wav(&mut app, &flat);
    app.model.master.set_eq(12, -12, 12);
    wav(&mut app, &boosted);
    assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
    // Back to flat gives the first file again.
    app.model.master.reset_eq();
    wav(&mut app, &boosted);
    assert_eq!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
    // So do a master volume and a track's volume.
    app.model.master.volume = Volume::clamped(50);
    wav(&mut app, &boosted);
    assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
    app.model.master.volume = Volume::clamped(100);
    row_mut(&mut app.model, 0)?.strip.volume = Volume::clamped(50);
    wav(&mut app, &boosted);
    assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
    // Restore the whole strip so only the equalizer differs.
    let strip = &mut row_mut(&mut app.model, 0)?.strip;
    *strip = original;
    strip.eq.low = 12;
    wav(&mut app, &boosted);
    assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
    Ok(())
}

#[test]
fn exporting_an_empty_pattern_is_an_error() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut app, host) = quiet_with_host();
    app.model.rows.clear();
    for (name, action) in [("empty.mid", Export::Midi), ("empty.wav", Export::Wav)] {
        let path = directory.path().join(name);
        export(&mut app, &host, action, &path);
        assert!(!path.exists());
        assert!(status_text(&app)?.starts_with("Could not export"));
        assert_eq!(app.shown().map(|s| s.level), Some(Level::Error));
    }
    Ok(())
}

#[test]
fn exporting_the_overview_writes_an_svg_page() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("overview.svg");
    let (mut app, host) = quiet_with_host();
    export(&mut app, &host, Export::Overview, &path);
    let text = std::fs::read_to_string(&path)?;
    assert!(text.starts_with("<?xml"));
    assert!(text.contains(r#"width="1000""#));
    // The title is the name of the file the pattern is in, which is none yet.
    assert!(text.contains("<title>Untitled</title>"));
    assert!(text.contains("<desc>100 bpm, realigns every 15 beats</desc>"));
    // The four tracks are named by number and instrument.
    assert!(text.contains(">4 Kick · RF</text>"));
    assert_eq!(status_text(&app)?, "Exported overview.svg");
    assert_eq!(app.shown().map(|s| s.level), Some(Level::Info));
    assert_eq!(
        host.borrow().asked,
        vec![FileRequest::Export(Export::Overview)]
    );
    Ok(())
}

#[test]
fn the_overview_file_leaves_room_for_its_title_above_the_first_line() -> Result<(), Box<dyn Error>>
{
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("overview.svg");
    let (mut app, host) = quiet_with_host();
    export(&mut app, &host, Export::Overview, &path);
    let text = std::fs::read_to_string(&path)?;
    // The page is as tall as the same overview laid out with the header's room.
    let state = OverviewState::of(&app.model);
    let overview = state.overview().ok_or("no overview")?;
    let expected = overview_sheet(overview, OVERVIEW_FILE_WIDTH, HEADER_HEIGHT);
    let tag = text.lines().nth(1).ok_or("no svg tag")?;
    let height: f32 = tag
        .split(r#" height=""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .and_then(|height| height.parse().ok())
        .ok_or("no height")?;
    assert!((height - expected.height()).abs() < 0.01, "{height}");
    // And the lane labels start below the subtitle, which ends at y = 54.
    let first_label = text
        .lines()
        .find(|line| line.contains(">1 Ride · Bow</text>"))
        .ok_or("no label")?;
    let y: f32 = first_label
        .split(r#" y=""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .and_then(|y| y.parse().ok())
        .ok_or("no y")?;
    assert!(y > 54.0, "{y}");
    Ok(())
}

/// The labels of the lanes the file draws fainter, and the file with strengths taken out.
fn dimmed_in_file(text: &str) -> Result<(Vec<String>, Vec<String>), Box<dyn Error>> {
    let document = roxmltree::Document::parse(text)?;
    let dimmed = document
        .descendants()
        .filter(|node| node.has_tag_name("text") && node.attribute("font-size") == Some("11"))
        .filter(|node| node.attribute("fill-opacity").is_some())
        .filter_map(|node| node.text().map(str::to_owned))
        .collect();
    let shapes = document
        .descendants()
        .filter(roxmltree::Node::is_element)
        .map(|node| {
            let attributes: Vec<String> = node
                .attributes()
                .filter(|attribute| !attribute.name().ends_with("-opacity"))
                .map(|attribute| format!("{}={}", attribute.name(), attribute.value()))
                .collect();
            format!("{} {attributes:?}", node.tag_name().name())
        })
        .collect();
    Ok((dimmed, shapes))
}

#[test]
fn the_file_dims_the_lanes_that_are_not_heard_like_the_panel() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let mut files = Vec::new();
    // All on, the snare muted, only the kick soloed.
    for (name, edit) in [
        ("on.svg", &(|_: &mut Model| {}) as &dyn Fn(&mut Model)),
        ("muted.svg", &|model: &mut Model| {
            for row in model.rows.iter_mut().take(1) {
                row.muted = true;
            }
        }),
        ("solo.svg", &|model: &mut Model| {
            for row in model.rows.iter_mut().skip(1).take(1) {
                row.solo = true;
            }
        }),
    ] {
        let path = directory.path().join(name);
        let (mut app, host) = quiet_with_host();
        app.model = ui_tests::model_from(ui_tests::COMBINED)?;
        edit(&mut app.model);
        export(&mut app, &host, Export::Overview, &path);
        files.push(std::fs::read_to_string(&path)?);
    }
    // Three different files.
    let distinct: std::collections::BTreeSet<&String> = files.iter().collect();
    assert_eq!(distinct.len(), 3);
    let reports: Vec<(Vec<String>, Vec<String>)> = files
        .iter()
        // A file that does not parse reports nothing, and the checks below fail.
        .map(|text| dimmed_in_file(text).unwrap_or_default())
        .collect();
    let dimmed: Vec<Vec<String>> = reports.iter().map(|report| report.0.clone()).collect();
    assert_eq!(
        dimmed,
        [
            vec![],
            vec!["1 Snare · Centre"],
            vec!["1 Snare · Centre", "3 Hi-hat · Bow · Closed"]
        ]
    );
    // Everything is where it was, and the same meetings are marked.
    assert!(
        reports
            .iter()
            .zip(reports.iter().skip(1))
            .all(|(a, b)| a.1 == b.1)
    );
    Ok(())
}

#[test]
fn the_title_of_the_overview_file_is_escaped() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("overview.svg");
    let (mut app, host) = quiet_with_host();
    app.save_point = SavePoint::File {
        path: PathBuf::from("a&b<script>\"c.tar.json"),
        holds: app.model.clone(),
    };
    export(&mut app, &host, Export::Overview, &path);
    let text = std::fs::read_to_string(&path)?;
    assert!(text.contains("<title>a&amp;b&lt;script&gt;&quot;c.tar</title>"));
    assert!(!text.contains("<script>"));
    Ok(())
}

#[test]
fn an_overview_that_is_not_shown_is_not_exported_and_says_why() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("overview.svg");
    let mut with_own_tempo = quiet();
    with_own_tempo
        .model
        .set_own_bpm(0, Some(Tempo::clamped(120)));
    let mut too_long = quiet();
    for (row, length) in [32, 31, 29, 27].into_iter().enumerate() {
        too_long.model.set_length(row, length);
    }
    let mut empty = quiet();
    empty.model.rows.clear();
    for (mut app, reason) in [
        (with_own_tempo, "a track has its own tempo"),
        (too_long, "the pattern takes too many steps or beats"),
        (empty, "there are no tracks"),
    ] {
        let host = fake::host([]);
        app.host = Box::new(FakeHost(Rc::clone(&host)));
        export(&mut app, &host, Export::Overview, &path);
        let text = status_text(&app)?;
        assert!(
            text.starts_with(&format!("Could not export the overview: {reason}")),
            "{text}"
        );
        assert_eq!(app.shown().map(|s| s.level), Some(Level::Error));
        // Nobody was asked for a file, and none was written.
        assert_eq!(host.borrow().asked, Vec::new());
        assert!(!path.exists());
    }
    Ok(())
}

#[test]
fn cancelling_the_overview_export_changes_nothing() {
    let (mut app, host) = quiet_with_host();
    app.perform(
        MenuAction::Export(Export::Overview),
        &egui::Context::default(),
        Instant::now(),
    );
    assert_eq!(
        host.borrow().asked,
        vec![FileRequest::Export(Export::Overview)]
    );
    assert!(host.borrow().jobs.is_empty());
    assert!(app.shown().is_none());
    assert!(app.export.is_none());
}

/// The warning comes back with every arrangement that is built, and one is
/// built again when the audio thread had no room for it.
#[test]
fn a_warning_built_again_does_not_hide_why_nothing_was_exported() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let exported = directory.path().join("loop.wav");
    let (mut app, output, host) = with_sound();
    app.send_changes();
    let missing = directory.path().join("missing.wav");
    app.model.set_sound(0, SoundChoice::file(missing));
    output.borrow_mut().queue = Queue::Full(2);
    export(&mut app, &host, Export::Wav, &exported);
    assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
    // What the next frames do: two refusals, then it is taken.
    assert!(app.send_changes());
    assert!(app.send_changes());
    assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
    assert!(!app.send_changes());
    assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
    assert_eq!(app.shown().map(|shown| shown.level), Some(Level::Error));
    // The warning that was held back still counts: the file is tried
    // again at the next Play, which then reports it.
    assert!(matches!(app.sounds, Sounds::StandIn(_)));
    app.toggle_play();
    assert!(sound_text(&app)?.ends_with("using a synthesised sound instead"));
    Ok(())
}

#[test]
fn a_new_output_does_not_hide_why_nothing_was_exported() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let missing = directory.path().join("missing.wav");
    let (mut app, output, host) = refused_export(directory.path(), missing)?;
    // The device goes away and another one takes its place, unasked.
    output.borrow_mut().failed = true;
    let next = fake::output();
    host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
    let now = host.borrow().clock;
    app.audio
        .reconnect_if_needed(app.host.as_mut(), app.model.bpm, now);
    app.send_changes();
    assert!(matches!(
        calls(&next).as_slice(),
        [Call::Arrangement(_), Call::Tempo(_), Call::Master(_)]
    ));
    assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
    // Play asks about the sound again, and is told.
    app.toggle_play();
    assert!(sound_text(&app)?.ends_with("using a synthesised sound instead"));
    Ok(())
}

/// A file written a moment ago is looked at again by every export, which
/// has the arrangement sent again: that alone is no news either.
#[test]
fn an_output_that_comes_back_after_a_refused_export_does_not_hide_why() -> Result<(), Box<dyn Error>>
{
    let directory = tempfile::tempdir()?;
    let broken = directory.path().join("hit.wav");
    std::fs::write(&broken, b"not a sound")?;
    let (mut app, output, host) = with_sound();
    app.set_custom_sound(0, broken);
    app.send_changes();
    assert!(sound_text(&app)?.ends_with("using a synthesised sound instead"));
    // The device goes away, and nothing takes its place yet.
    output.borrow_mut().failed = true;
    let exported = directory.path().join("loop.wav");
    export(&mut app, &host, Export::Wav, &exported);
    assert!(status_text(&app)?.starts_with("Could not export loop.wav"));

    let next = fake::output();
    host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
    let later = host.borrow().clock + RECONNECT_INTERVAL;
    app.audio
        .reconnect_if_needed(app.host.as_mut(), app.model.bpm, later);
    app.send_changes();
    assert!(matches!(
        calls(&next).as_slice(),
        [Call::Arrangement(_), Call::Tempo(_), Call::Master(_)]
    ));
    assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
    // Play asks about the sound, and is told.
    app.toggle_play();
    assert!(sound_text(&app)?.ends_with("using a synthesised sound instead"));
    Ok(())
}

#[test]
fn exporting_leaves_playback_alone_when_a_file_read_again_is_the_same() -> Result<(), Box<dyn Error>>
{
    for playback_rate in [44_100, EXPORT_SAMPLE_RATE] {
        let directory = tempfile::tempdir()?;
        // Written a moment before it is loaded, so its look is not trusted.
        let sound = write_wav(directory.path(), "ride.wav")?;
        let exported = directory.path().join("loop.wav");
        let (mut app, output, host) = with_sound();
        output.borrow_mut().sample_rate = playback_rate;
        app.set_custom_sound(0, sound);
        app.send_changes();
        output.borrow_mut().calls.clear();
        let reads = app.library.reads();

        export(&mut app, &host, Export::Wav, &exported);
        assert!(exported.is_file());
        // The file was read again, and is the same: playback is not given
        // its sound anew, which would cut off a hit that is ringing.
        assert!(app.library.reads() > reads);
        assert!(has_arrangement(&app));
        app.send_changes();
        assert_eq!(calls(&output), Vec::new());
    }
    Ok(())
}

#[test]
fn exporting_tells_playback_of_a_missing_sound_file_that_is_back() -> Result<(), Box<dyn Error>> {
    for playback_rate in [44_100, EXPORT_SAMPLE_RATE] {
        let directory = tempfile::tempdir()?;
        let sound = directory.path().join("hit.wav");
        let exported = directory.path().join("loop.wav");
        let (mut app, output, host) = with_sound();
        output.borrow_mut().sample_rate = playback_rate;
        app.set_custom_sound(0, sound.clone());
        app.send_changes();
        assert!(matches!(app.sounds, Sounds::StandIn(_)));

        // The file is put back while the pattern plays, and a WAV is exported.
        write_wav(directory.path(), "hit.wav")?;
        output.borrow_mut().calls.clear();
        export(&mut app, &host, Export::Wav, &exported);
        assert!(exported.is_file());

        // What the end of the frame does: playback gets the file too.
        app.send_changes();
        assert!(matches!(app.sounds, Sounds::AsChosen));
        let sent = calls(&output);
        let arrangement = sent
            .first()
            .and_then(Call::arrangement)
            .ok_or("no arrangement was sent")?;
        assert_eq!(
            arrangement.sound(0),
            Some(&fresh_sound(&sound, playback_rate)?)
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_bad_sound_file_replaced_by_a_good_one_that_looks_alike_is_played_and_exported()
-> Result<(), Box<dyn Error>> {
    let then = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let set_time = |path: &Path| -> Result<(), Box<dyn Error>> {
        let file = std::fs::File::options().write(true).open(path)?;
        Ok(file.set_modified(then)?)
    };
    let directory = tempfile::tempdir()?;
    let good = write_wav(directory.path(), "good.wav")?;
    set_time(&good)?;
    // As long as the good one, with the same time, and not a WAV file.
    let sound = directory.path().join("take.wav");
    let length = usize::try_from(std::fs::metadata(&good)?.len())?;
    std::fs::write(&sound, vec![b'x'; length])?;
    set_time(&sound)?;
    let exported = directory.path().join("loop.wav");

    // Playback and the export both find it bad, each at its own rate.
    let (mut app, output, host) = with_sound();
    output.borrow_mut().sample_rate = 44_100;
    app.set_custom_sound(0, sound.clone());
    app.send_changes();
    assert!(matches!(app.sounds, Sounds::StandIn(_)));
    export(&mut app, &host, Export::Wav, &exported);
    assert!(!exported.exists());

    // The good file is moved into its place: Play and the export use it.
    std::fs::rename(&good, &sound)?;
    app.toggle_play();
    assert!(matches!(app.sounds, Sounds::AsChosen));
    export(&mut app, &host, Export::Wav, &exported);
    assert!(exported.is_file());
    Ok(())
}

#[test]
fn exporting_reads_a_replaced_sound_file_again_for_playback_too() -> Result<(), Box<dyn Error>> {
    for playback_rate in [44_100, EXPORT_SAMPLE_RATE] {
        let directory = tempfile::tempdir()?;
        let sound = write_wav(directory.path(), "hit.wav")?;
        age(&sound)?;
        let exported = directory.path().join("loop.wav");
        let (mut app, output, host) = with_sound();
        output.borrow_mut().sample_rate = playback_rate;
        app.set_custom_sound(0, sound.clone());
        app.send_changes();
        // Warm the export's own cache, and see that an unchanged file changes nothing.
        export(&mut app, &host, Export::Wav, &exported);
        assert!(has_arrangement(&app));
        let old = std::fs::read(&exported)?;

        replace_wav(&sound)?;
        output.borrow_mut().calls.clear();
        export(&mut app, &host, Export::Wav, &exported);

        let control = directory.path().join("control.wav");
        let (mut fresh, fresh_host) = quiet_with_host();
        fresh.set_custom_sound(0, sound.clone());
        export(&mut fresh, &fresh_host, Export::Wav, &control);
        let new = std::fs::read(&exported)?;
        assert_ne!(new, old);
        assert_eq!(new, std::fs::read(&control)?);

        // What the end of the frame does.
        app.send_changes();
        let sent = calls(&output);
        let arrangement = sent
            .first()
            .and_then(Call::arrangement)
            .ok_or("no arrangement was sent")?;
        assert_eq!(
            arrangement.sound(0),
            Some(&fresh_sound(&sound, playback_rate)?)
        );
    }
    Ok(())
}

#[test]
fn a_refused_export_says_why_even_when_playback_changes_too() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let sound = write_wav(directory.path(), "hit.wav")?;
    let exported = directory.path().join("loop.wav");
    let (mut app, _output, host) = with_sound();
    app.set_custom_sound(0, sound.clone());
    app.send_changes();

    std::fs::remove_file(&sound)?;
    export(&mut app, &host, Export::Wav, &exported);
    // The user asks for the sound that is gone, which playback has to tell then.
    app.set_custom_sound(0, sound);
    // What the end of the frame does.
    app.send_changes();
    assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
    assert!(!exported.exists());
    assert!(matches!(app.sounds, Sounds::StandIn(_)));
    assert!(has_arrangement(&app));
    Ok(())
}

#[test]
fn a_wav_export_needs_no_file_for_a_track_that_is_not_heard() -> Result<(), Box<dyn Error>> {
    let silencers: [Change; 2] = [
        |app| {
            for second in app.model.rows.iter_mut().skip(1).take(1) {
                second.solo = true;
            }
        },
        |app| {
            for first in app.model.rows.iter_mut().take(1) {
                first.muted = true;
            }
        },
    ];
    for silence_the_first in silencers {
        let directory = tempfile::tempdir()?;
        let missing = directory.path().join("gone.wav");
        let exported = directory.path().join("loop.wav");
        let control = directory.path().join("control.wav");
        // A first track of five steps against a second of four: without
        // the first the pattern would be shorter.
        let groove = || {
            let (mut app, host) = quiet_with_host();
            app.model.rows.truncate(2);
            app.model.set_notation(0, "X....");
            app.model.set_notation(1, "..X.");
            silence_the_first(&mut app);
            (app, host)
        };
        let (mut with_builtin, host) = groove();
        export(&mut with_builtin, &host, Export::Wav, &control);

        let (mut app, host) = groove();
        app.set_custom_sound(0, missing.clone());
        export(&mut app, &host, Export::Wav, &exported);
        assert_eq!(std::fs::read(&exported)?, std::fs::read(&control)?);
        // Playback still needs the file, and says that it is not there.
        let (_, problems) = app.resolve_arrangement(&Snapshot::of(&app.model), 44_100);
        assert_eq!(problems.len(), 1);

        // A file that is there is not read for a track that is not heard.
        app.set_custom_sound(0, write_wav(directory.path(), "gone.wav")?);
        export(&mut app, &host, Export::Wav, &exported);
        assert_eq!(app.library.cached_files(), 0);

        // Heard again, a missing file refuses the export.
        std::fs::remove_file(&missing)?;
        std::fs::remove_file(&exported)?;
        for row in &mut app.model.rows {
            row.muted = false;
            row.solo = false;
        }
        export(&mut app, &host, Export::Wav, &exported);
        assert!(!exported.exists());
        assert!(
            status_text(&app)?.starts_with("Could not export loop.wav: could not read gone.wav")
        );
    }
    Ok(())
}

#[test]
fn a_track_that_is_not_heard_does_not_make_the_wav_file_longer() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("loop.wav");
    let length = |seconds: f64| -> Result<(Duration, u64), Box<dyn Error>> {
        let (mut app, host) = quiet_with_host();
        app.model.rows.truncate(2);
        let muted = app.model.rows.first_mut().ok_or("no track")?;
        muted.muted = true;
        muted.set_instrument(cymbal(seconds)?);
        let ring_out = WavFile::of(&app.model, &mut app.library)?.ring_out();
        let (all, _) = app.resolve_arrangement(&Snapshot::of(&app.model), 8_000);
        assert!(all.sound(0).ok_or("no sound")?.frames() > 0);
        export(&mut app, &host, Export::Wav, &path);
        Ok((ring_out, std::fs::metadata(&path)?.len()))
    };
    assert_eq!(length(0.5)?, length(6.0)?);
    Ok(())
}

#[test]
fn a_track_wav_keeps_the_chosen_sound_across_save_and_reopen() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let mut app = quiet();
    app.model.set_sound(0, SoundChoice::builtin(1));
    let dark = row(&app.model, 0)?.stand_in();
    let wav = dir.path().join("unplugged.wav");
    app.set_custom_sound(0, wav.clone());
    let path = dir.path().join("pattern.json");
    syzygy_document::storage::save(&path, &app.model)?;
    let reopened = syzygy_document::storage::load(&path)?;
    let track = row(&reopened, 0)?;
    assert_eq!(track.voice(), syzygy_document::instrument::Voice::File(wav));
    assert_eq!(track.stand_in(), dark);
    Ok(())
}

#[test]
fn exporting_wav_with_a_custom_sound_works() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let sound = write_wav(directory.path(), "hit.wav")?;
    let path = directory.path().join("groove.wav");
    let (mut app, host) = quiet_with_host();
    app.set_custom_sound(0, sound);
    export(&mut app, &host, Export::Wav, &path);
    assert!(std::fs::read(&path)?.starts_with(b"RIFF"));
    assert_eq!(
        status_text(&app)?,
        "Exported 15 beats, plus 1.0 s to ring out, to groove.wav"
    );
    Ok(())
}

/// Without a sound card nothing is built for playback, so only an export can let go.
#[test]
fn an_export_lets_go_of_a_sound_file_that_no_track_uses_any_more() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("groove.wav");
    let (mut app, host) = quiet_with_host();
    app.set_custom_sound(0, write_wav(directory.path(), "hit.wav")?);
    export(&mut app, &host, Export::Wav, &path);
    assert_eq!(app.library.cached_files(), 1);
    app.model.set_sound(0, SoundChoice::builtin(0));
    export(&mut app, &host, Export::Wav, &path);
    assert_eq!(app.library.cached_files(), 0);
    Ok(())
}

#[test]
fn exporting_wav_with_a_missing_custom_sound_is_refused() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("groove.wav");
    let (mut app, host) = quiet_with_host();
    app.set_custom_sound(0, directory.path().join("gone.wav"));
    export(&mut app, &host, Export::Wav, &path);
    assert!(!path.exists());
    assert!(status_text(&app)?.starts_with("Could not export groove.wav: could not read gone.wav"));
    assert_eq!(app.shown().map(|s| s.level), Some(Level::Error));
    Ok(())
}

#[test]
fn exporting_wav_with_every_track_muted_is_refused() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("quiet.wav");
    let (mut app, host) = quiet_with_host();
    for row in &mut app.model.rows {
        row.muted = true;
    }
    export(&mut app, &host, Export::Wav, &path);
    assert!(!path.exists());
    assert_eq!(
        status_text(&app)?,
        "Could not export quiet.wav: every track is muted or not soloed"
    );
    Ok(())
}

#[test]
fn a_pattern_the_exporter_refuses_shows_the_reason() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("never.mid");
    let result = export_file(&path, Some("1 beat".to_owned()), |_| {
        Err(ExportError::TooLong)
    });
    assert!(!path.exists());
    assert_eq!(
        result,
        Err(
            "Could not export never.mid: the pattern is too long or too dense to export".to_owned()
        )
    );
    Ok(())
}

// ---- exports in the background -----------------------------------------

#[test]
fn an_export_runs_in_the_background_and_reports_when_it_is_done() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("beat.wav");
    let (mut app, host) = quiet_with_host();
    row_mut(&mut app.model, 0)?.set_instrument(cymbal(2.2)?);
    let mut harness = harness_for(app);
    harness.run();
    answer(&host, path.clone());
    harness.get_by_label("Export WAV…").click();
    harness.run();
    // Handed over to the other thread, which has not run yet.
    harness.get_by_label("Exporting…");
    assert_eq!(host.borrow().jobs.len(), 1);
    assert!(!path.exists());

    // While it runs, the export buttons are off and a second export is not started.
    assert!(
        harness
            .get_by_label("Export WAV…")
            .accesskit_node()
            .is_disabled()
    );
    assert!(
        harness
            .get_by_label("Export MIDI…")
            .accesskit_node()
            .is_disabled()
    );
    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .perform(MenuAction::Export(Export::Midi), &ctx, Instant::now());
    harness
        .state_mut()
        .perform(MenuAction::Export(Export::Wav), &ctx, Instant::now());
    assert_eq!(host.borrow().asked, vec![FileRequest::Export(Export::Wav)]);
    harness
        .state_mut()
        .perform(MenuAction::Export(Export::Overview), &ctx, Instant::now());
    assert_eq!(host.borrow().asked, vec![FileRequest::Export(Export::Wav)]);
    assert!(
        harness
            .get_by_label("Export overview…")
            .accesskit_node()
            .is_disabled()
    );

    // One delayed wake for all the progress, then immediate completion.
    let (wake, requests) = std::sync::mpsc::channel();
    harness.ctx.set_repaint_observer(move |request| {
        let _ = wake.send(request.delay);
    });
    fake::run_jobs(&host);
    assert_eq!(
        requests.try_iter().filter(|delay| !delay.is_zero()).count(),
        1
    );
    harness.run();
    harness.get_by_label("Exported 15 beats, plus 2.2 s to ring out, to beat.wav");
    assert!(std::fs::read(&path)?.starts_with(b"RIFF"));
    assert!(
        !harness
            .get_by_label("Export WAV…")
            .accesskit_node()
            .is_disabled()
    );
    assert!(harness.state().export.is_none());
    Ok(())
}

#[test]
fn an_export_that_stops_without_a_result_is_reported() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (app, host) = quiet_with_host();
    let mut harness = harness_for(app);
    harness.run();
    answer(&host, directory.path().join("never.mid"));
    harness.get_by_label("Export MIDI…").click();
    harness.run();
    // The thread dies before it can answer: its job is dropped, never run.
    host.borrow_mut().jobs.clear();
    harness.run();
    harness.get_by_label("The export stopped before it was finished");
    assert!(harness.state().export.is_none());
    Ok(())
}

/// What an export that works writes.
fn write_data(out: &mut BufWriter<File>) -> Result<(), ExportError> {
    out.write_all(b"data").map_err(ExportError::Svg)
}

#[test]
fn an_export_job_says_what_it_wrote_or_why_it_could_not() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("beat.bin");
    let length = || Some("3½ beats".to_owned());
    assert_eq!(
        export_file(&path, length(), write_data),
        Ok("Exported 3½ beats to beat.bin".to_owned())
    );
    assert_eq!(std::fs::read(&path)?, b"data");
    // An export that fails half way leaves the old file untouched, and no other file.
    let result = export_file(&path, length(), |out| {
        out.write_all(b"half").map_err(ExportError::Svg)?;
        Err(ExportError::TooLong)
    });
    assert_eq!(
        result,
        Err("Could not export beat.bin: the pattern is too long or too dense to export".to_owned())
    );
    assert_eq!(std::fs::read(&path)?, b"data");
    assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
    // A folder that is not there.
    let missing = directory.path().join("no").join("beat.bin");
    let result = export_file(&missing, length(), write_data);
    assert!(
        matches!(&result, Err(text) if text.starts_with("Could not export beat.bin: ")),
        "{result:?}"
    );
    Ok(())
}
