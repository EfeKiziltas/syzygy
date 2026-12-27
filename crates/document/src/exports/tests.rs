//! Tests of what goes into the exported files.

use std::error::Error;
use std::io::Cursor;

use syzygy_engine::Instrument;

use super::*;
use crate::arrangement::arrange;
use crate::fixtures::{four_tracks, row_mut, sixteenths};
use crate::model::{SoundChoice, StepChoice};
use crate::sound_library::Lost;
use crate::volume::Volume;

type TestResult = Result<(), Box<dyn Error>>;

/// The overview in `file` on a page `width` wide.
fn page(file: &OverviewFile, width: f32) -> Result<String, Box<dyn Error>> {
    let mut bytes = Vec::new();
    file.write_page(&mut bytes, width)?;
    Ok(String::from_utf8(bytes)?)
}

/// A snare in "3 over 4" and a kick in quarters: they meet every 4 beats, and
/// realign after 28.
fn three_over_four() -> Result<Model, Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Snare, "Xxx"), (Instrument::Kick, "Xxxxxxx")]);
    let over = StepChoice::Tuplet {
        strokes: 3,
        beats: 4,
    };
    row_mut(&mut model, 0)?.step = over;
    row_mut(&mut model, 1)?.step = StepChoice::Quarter;
    Ok(model)
}

#[test]
fn a_track_that_is_not_heard_has_no_notes_and_leaves_the_length_as_it_is() -> TestResult {
    let mut model = four_tracks();
    let whole = MidiFile::of(&model)?;
    // Without it the others would realign sooner.
    row_mut(&mut model, 0)?.muted = true;
    let without = MidiFile::of(&model)?;
    assert_eq!(without.span(), Beats::from_integer(15));
    assert_eq!(without.span(), whole.span());
    assert_eq!(
        WavFile::of(&model, &mut SoundLibrary::new())?.span(),
        whole.span()
    );
    let written = |file: &MidiFile| -> Result<usize, ExportError> {
        let mut bytes = Vec::new();
        file.write(&mut bytes)?;
        Ok(bytes.len())
    };
    assert!(written(&without)? < written(&whole)?);
    Ok(())
}

#[test]
fn a_file_that_would_be_silent_is_refused_and_so_is_one_of_no_tracks() {
    let mut model = four_tracks();
    for row in &mut model.rows {
        row.muted = true;
    }
    let mut library = SoundLibrary::new();
    let mut refused = |model: &Model, refusal: &Refusal| {
        assert_eq!(MidiFile::of(model).err().as_ref(), Some(refusal));
        let wav = WavFile::of(model, &mut library).err();
        assert_eq!(wav.as_ref(), Some(refusal));
    };
    refused(&model, &Refusal::NothingHeard);
    model.rows.clear();
    refused(&model, &Refusal::NoTracks);
    assert_eq!(
        Refusal::NothingHeard.to_string(),
        "every track is muted or not soloed"
    );
}

#[test]
fn a_wav_file_lasts_as_long_as_the_pattern_at_its_tempo_and_rings_out() -> TestResult {
    let mut model = four_tracks();
    // 15 beats of two thirds of a second.
    model.bpm = Tempo::new(90)?;
    let file = WavFile::of(&model, &mut SoundLibrary::new())?;
    let mut bytes = Cursor::new(Vec::new());
    file.write(&mut bytes)?;
    bytes.set_position(0);
    let frames = hound::WavReader::new(bytes)?.duration();
    let seconds = f64::from(frames) / f64::from(EXPORT_SAMPLE_RATE);
    let expected = 10.0 + file.ring_out().as_secs_f64();
    assert!((seconds - expected).abs() < 0.001, "{seconds} {expected}");
    Ok(())
}

#[test]
fn a_wav_file_is_as_loud_as_the_master_is_set() -> TestResult {
    let mut model = four_tracks();
    let mut loudest = |volume| -> Result<i32, Box<dyn Error>> {
        model.master.volume = Volume::clamped(volume);
        let mut bytes = Cursor::new(Vec::new());
        WavFile::of(&model, &mut SoundLibrary::new())?.write(&mut bytes)?;
        bytes.set_position(0);
        let samples = hound::WavReader::new(bytes)?.into_samples::<i32>();
        let samples: Vec<i32> = samples.collect::<Result<_, _>>()?;
        Ok(samples.iter().map(|sample| sample.abs()).max().unwrap_or(0))
    };
    let (full, turned_down) = (loudest(100)?, loudest(50)?);
    assert!(
        0 < turned_down && turned_down < full,
        "{turned_down} {full}"
    );
    assert_eq!(loudest(0)?, 0);
    Ok(())
}

#[test]
fn playback_and_export_close_the_same_hat_even_when_both_tracks_use_one_wav() -> TestResult {
    use crate::instrument::kit::Kit;
    use syzygy_audio::Mixer;
    use syzygy_engine::Articulation::{HatBowOpen, HatPedal};

    // At 120 bpm, the pedal is 6,000 frames after the open stroke. A
    // constant sample makes the three millisecond fade directly measurable.
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("both.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec)?;
    for _ in 0..30_000 {
        writer.write_sample(4_096_i16)?;
    }
    writer.finalize()?;
    let mut model = sixteenths(&[(Instrument::HiHat, "X..."), (Instrument::HiHat, ".X..")]);
    model.bpm = Tempo::new(120)?;
    for (row, stroke) in [HatBowOpen, HatPedal].into_iter().enumerate() {
        let variant = Kit::shipped().preset(stroke).ok_or("no hat")?.variant();
        model.set_sound(
            row,
            SoundChoice {
                variant,
                file: Some(path.clone()),
            },
        );
    }
    let mut library = SoundLibrary::new();
    for (muted, solo, close) in [
        (false, false, true),
        (true, false, false),
        (false, true, false),
    ] {
        row_mut(&mut model, 0)?.solo = solo;
        row_mut(&mut model, 1)?.muted = muted;
        let (mix, issues) = arrange(&Snapshot::of(&model), &mut library, 48_000);
        assert_eq!(issues, []);
        let mut player = Mixer::new(48_000, model.bpm);
        let _ = player.sequencer_mut().set_arrangement(mix);
        player.snap_master(model.master.to_settings());
        player.sequencer_mut().play();
        let mut live = vec![0.0; 72_000];
        let (beat, tail) = live.split_at_mut(24_000);
        for chunk in beat.chunks_mut(127) {
            player.render(chunk);
        }
        player.sequencer_mut().stop();
        for chunk in tail.chunks_mut(503) {
            player.render(chunk);
        }
        let first = *live.first().ok_or("no hit")?;
        assert!(first > 0.0);
        let levels = if close {
            [2.0, 1.5, 1.0, 1.0]
        } else {
            [1.0, 1.0, 1.0, 0.0]
        };
        for (frame, level) in [6_000, 6_072, 6_144, 34_000].into_iter().zip(levels) {
            let actual = *live.get(frame).ok_or("missing frame")?;
            assert!(
                (actual - first * level).abs() < 1e-6,
                "frame {frame}, close {close}: {actual}"
            );
        }
        let mut bytes = Cursor::new(Vec::new());
        WavFile::of(&model, &mut library)?.write(&mut bytes)?;
        bytes.set_position(0);
        let mut wav = hound::WavReader::new(bytes)?;
        assert_eq!(usize::try_from(wav.duration())?, live.len());
        for (frame, (heard, sample)) in live.iter().zip(wav.samples::<i16>()).enumerate() {
            let pcm = (heard * f32::from(i16::MAX)).round();
            assert!((pcm - f32::from(sample?)).abs() < 0.5, "frame {frame}");
        }
    }
    Ok(())
}

#[test]
fn a_wav_file_is_not_made_with_another_sound_than_the_one_chosen() -> TestResult {
    let folder = tempfile::tempdir()?;
    let gone = folder.path().join("gone.wav");
    let mut model = four_tracks();
    model.set_sound(0, SoundChoice::file(gone.clone()));
    let mut library = SoundLibrary::new();
    let refusal = WavFile::of(&model, &mut library).err().ok_or("a file")?;
    assert!(refusal.to_string().starts_with("could not read gone.wav"));
    assert!(matches!(refusal, Refusal::Sound(problem) if problem.file == Some(gone)));
    // Nobody misses it while the track is not heard.
    row_mut(&mut model, 0)?.muted = true;
    assert!(WavFile::of(&model, &mut library)?.ring_out() > Duration::ZERO);
    Ok(())
}

/// A sound that was read before goes on playing, but a file must not get it.
#[test]
fn a_sound_file_that_is_gone_stops_a_wav_file_even_if_its_sound_is_known() -> TestResult {
    let folder = tempfile::tempdir()?;
    let hit = folder.path().join("hit.wav");
    let mut model = four_tracks();
    WavFile::of(&model, &mut SoundLibrary::new())?.write(std::fs::File::create(&hit)?)?;
    model.set_sound(0, SoundChoice::file(hit.clone()));
    let mut library = SoundLibrary::new();
    WavFile::of(&model, &mut library)?;

    std::fs::remove_file(&hit)?;
    library.reread_changed(Lost::Keep);
    let refusal = WavFile::of(&model, &mut library).err().ok_or("a file")?;
    assert!(matches!(refusal, Refusal::Sound(problem) if problem.file == Some(hit)));
    let (playing, problems) = arrange(&Snapshot::of(&model), &mut library, EXPORT_SAMPLE_RATE);
    assert_eq!(problems, []);
    assert!(playing.sound(0).ok_or("no sound")?.frames() > 0);
    Ok(())
}

#[test]
fn a_mixed_instrument_names_each_drum_in_both_the_score_and_midi() -> TestResult {
    use crate::instrument::{MadeInstrument, Name, SoundList, Tint, kit::Kit};
    use std::sync::Arc;
    use syzygy_engine::Articulation::{Cowbell, Kick, RideEdge, SnareEdge};

    let kit = Kit::shipped();
    let mut sounds = Vec::new();
    for stroke in [SnareEdge, RideEdge, Kick, Cowbell] {
        sounds.push(
            kit.preset(stroke)
                .ok_or("missing preset")?
                .sound(kit)
                .clone(),
        );
    }
    let session = Arc::new(MadeInstrument {
        name: Name::new("Session")?,
        tint: Tint::Sand,
        sounds: SoundList::new(sounds)?,
    });
    let mut model = sixteenths(&[(Instrument::Ride, "X"); 4]);
    for i in 0..model.rows.len() {
        row_mut(&mut model, i)?.set_instrument(Arc::clone(&session));
        model.set_sound(i, SoundChoice::builtin(i));
    }
    let mut midi = Vec::new();
    MidiFile::of(&model)?.write(&mut midi)?;
    let svg = page(&OverviewFile::of(&model, "Mixed kit".to_owned())?, 800.0)?;
    for label in [
        "Session · Snare · Edge",
        "Session · Ride · Edge",
        "Session · Kick",
        "Session · Cowbell",
    ] {
        assert!(svg.contains(label), "{label}");
        assert!(
            midi.windows(label.len())
                .any(|name| name == label.as_bytes()),
            "{label}"
        );
    }
    Ok(())
}

#[test]
fn an_svg_marks_only_the_strokes_in_a_limb_conflict() -> TestResult {
    let mut model = sixteenths(&[
        (Instrument::Ride, "Xx"),
        (Instrument::Snare, "g."),
        (Instrument::HiHat, "XX"),
        (Instrument::Kick, "XX"),
    ]);
    row_mut(&mut model, 1)?.muted = true;
    let svg = page(&OverviewFile::of(&model, "Hands".to_owned())?, 800.0)?;
    assert!(svg.contains("Diamonds mark limb conflicts"));
    let diamonds: Vec<_> = svg.lines().filter(|s| s.contains("<path ")).collect();
    assert_eq!(diamonds.len(), 3);
    assert_eq!(diamonds.iter().filter(|s| s.contains("opacity")).count(), 1);

    model.set_notation(1, "..");
    let playable = page(&OverviewFile::of(&model, "Hands".to_owned())?, 800.0)?;
    assert!(!playable.contains("Diamonds"));
    assert!(!playable.contains("<path "));
    Ok(())
}

#[test]
fn the_overview_file_is_a_light_page_with_a_title_and_the_colours_of_the_tracks() -> TestResult {
    let mut model = three_over_four()?;
    row_mut(&mut model, 1)?.muted = true;
    let style = OverviewFile::of(&model, "Groove".to_owned())?.style;
    let light = |instrument: Instrument| Paint::from(instrument).shades().light;
    assert_eq!(
        style,
        SheetStyle {
            lanes: vec![light(Instrument::Snare), light(Instrument::Kick)],
            background: Colour::rgb(255, 255, 255),
            text: TEXT.light,
            highlight: MEETING.light,
            audible: vec![true, false],
            title: "Groove".to_owned(),
            subtitle: "100 bpm, realigns every 28 beats".to_owned(),
        }
    );
    Ok(())
}

#[test]
fn a_pattern_without_an_overview_has_no_overview_file() -> TestResult {
    let mut model = four_tracks();
    model.set_own_bpm(0, Some(Tempo::new(80)?));
    let refusal = OverviewFile::of(&model, String::new()).err();
    assert_eq!(
        refusal.ok_or("a file")?.to_string(),
        "a track has its own tempo, so the tracks do not share one beat"
    );
    Ok(())
}

/// The hex colour of `instrument` in the file.
fn file_colour(instrument: Instrument) -> String {
    let Colour { red, green, blue } = Paint::from(instrument).shades().light;
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// Where an attack box of the file starts, as (x, y): a rounded box has
/// them as attributes, and a box that runs on to the next line is a path
/// that starts one corner in.
fn attack_start(node: &roxmltree::Node) -> Option<(f32, f32)> {
    if node.has_tag_name("rect") {
        return Some((
            node.attribute("x")?.parse().ok()?,
            node.attribute("y")?.parse().ok()?,
        ));
    }
    let mut start = node.attribute("d")?.strip_prefix('M')?.split(' ');
    let corner: f32 = start.next()?.parse().ok()?;
    let y: f32 = start.next()?.parse().ok()?;
    Some((corner - syzygy_export::look::STEP_RADIUS, y))
}

/// The attack boxes of the file drawn in `colour`: boxes as tall as a lane, rounded or run on.
fn file_attacks<'a>(
    document: &'a roxmltree::Document<'_>,
    colour: &str,
) -> Vec<roxmltree::Node<'a, 'a>> {
    document
        .descendants()
        .filter(|node| node.attribute("fill") == Some(colour))
        .filter(|node| {
            let box_of_a_lane =
                node.attribute("height") == Some("20") && node.attribute("rx") == Some("3");
            (node.has_tag_name("rect") && box_of_a_lane) || node.has_tag_name("path")
        })
        .collect()
}

#[test]
fn a_step_cut_at_the_end_of_a_line_is_one_attack_and_a_tail_in_the_file() -> TestResult {
    let model = three_over_four()?;
    let (snare, kick) = (
        file_colour(Instrument::Snare),
        file_colour(Instrument::Kick),
    );
    let file = OverviewFile::of(&model, "T".to_owned())?;
    for (width, cut) in [(1000.0, 1), (700.0, 1), (1500.0, 0)] {
        let text = page(&file, width)?;
        let document = roxmltree::Document::parse(&text)?;
        // 21 snare strokes and 28 of the kick, however the lines cut them.
        assert_eq!(file_attacks(&document, &snare).len(), 21, "{width}");
        assert_eq!(file_attacks(&document, &kick).len(), 28, "{width}");
        // The part of a cut step in the next line is a bar with no corners, a third as tall.
        let tails: Vec<_> = document
            .descendants()
            .filter(|node| node.has_tag_name("rect") && node.attribute("rx") == Some("0"))
            .collect();
        assert_eq!(tails.len(), cut, "{width}");
        for tail in &tails {
            assert_eq!(tail.attribute("fill"), Some(snare.as_str()));
            assert_eq!(tail.attribute("height"), Some("7"));
        }
        // Where it is cut the box runs on to the edge of its line.
        let runs_on = document
            .descendants()
            .filter(|node| node.has_tag_name("path"))
            .count();
        assert_eq!(runs_on, cut, "{width}");
        let bands = document
            .descendants()
            .filter(|node| node.attribute("rx") == Some("5"))
            .count();
        assert_eq!(bands, 7, "{width}");
        // In the last beat only the kick has an attack box.
        let beat_lines: Vec<f32> = document
            .descendants()
            .filter(|node| {
                node.has_tag_name("line") && node.attribute("stroke-opacity") == Some("0.18")
            })
            .filter_map(|node| node.attribute("x1")?.parse().ok())
            .collect();
        let last = *beat_lines.last().ok_or("no beat line")?;
        let top: f32 = document
            .descendants()
            .filter(|node| {
                node.has_tag_name("line") && node.attribute("stroke-opacity") == Some("0.18")
            })
            .filter_map(|node| node.attribute("y1")?.parse().ok())
            .fold(0.0, f32::max);
        let late = |colour: &str| {
            file_attacks(&document, colour)
                .iter()
                .filter_map(attack_start)
                .filter(|(x, y)| *x >= last - 0.5 && *y > top)
                .count()
        };
        assert_eq!((late(&snare), late(&kick)), (0, 1), "{width}");
    }
    // The file has the page that is meant for it.
    let mut bytes = Vec::new();
    file.write(&mut bytes)?;
    assert_eq!(String::from_utf8(bytes)?, page(&file, OVERVIEW_FILE_WIDTH)?);
    Ok(())
}
