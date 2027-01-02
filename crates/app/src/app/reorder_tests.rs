//! Moving a track to another place, through the whole window: the keyboard and
//! the pointer, undo, what the audio is given, the overview and the files.

use std::error::Error;
use std::io::Cursor;
use std::time::Duration;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use syzygy_audio::{Arrangement, TrackId, Transport};
use syzygy_document::model::{Model, RowId, SoundChoice};
use syzygy_engine::{Instrument, Pattern, Tempo};
use syzygy_export::{export_span, midi_bytes};

use super::redraw::{FRAME_INTERVAL, MAX_WAIT};
use super::test_support::{is_off, quiet, quiet_for, quiet_with_host, with_sound, with_sound_for};
use super::ui_tests::{repaint_delay, row, tall, texts, window};
use super::{DrumApp, MenuAction};
use crate::fake::{self, Call, Queue, SharedHost, SharedOutput};
use crate::menu::Export;
use syzygy_document::fixtures::{four_tracks, twins};
use syzygy_document::storage;
use syzygy_document::volume::Volume;

type TestResult = Result<(), Box<dyn Error>>;

/// The names of the rows, top to bottom.
fn ids(harness: &Harness<'static, DrumApp>) -> Vec<RowId> {
    harness
        .state()
        .model
        .rows
        .iter()
        .map(|row| row.id)
        .collect()
}

/// `names` in the order that `order` (places of `names`) picks.
fn picked(names: &[RowId], order: &[usize]) -> Vec<RowId> {
    order
        .iter()
        .filter_map(|place| names.get(*place).copied())
        .collect()
}

/// Presses `key` while the keyboard is on the handle of track `number`.
fn press_on_handle(harness: &mut Harness<'static, DrumApp>, number: usize, key: egui::Key) {
    harness
        .get_by_label(&format!("Track {number} handle"))
        .focus();
    harness.run();
    harness.key_press(key);
    harness.run();
}

/// Presses the handle of track `from`, moves it to where the handle of track
/// `to` is, and keeps the button down. Says where the pointer is.
fn hold_handle(harness: &mut Harness<'static, DrumApp>, from: usize, to: usize) -> egui::Pos2 {
    let centre = |harness: &Harness<'static, DrumApp>, number: usize| {
        harness
            .get_by_label(&format!("Track {number} handle"))
            .rect()
            .center()
    };
    let (start, end) = (centre(harness, from), centre(harness, to));
    harness.hover_at(start);
    harness.step();
    harness.drag_at(start);
    harness.step();
    harness.hover_at(start + (end - start) * 0.5);
    harness.step();
    harness.hover_at(end);
    harness.run();
    end
}

/// Drags the handle of track `from` to where the handle of track `to` is, and lets go.
fn drag_handle(harness: &mut Harness<'static, DrumApp>, from: usize, to: usize) {
    let end = hold_handle(harness, from, to);
    harness.drop_at(end);
    harness.run();
}

/// How many times the output was told to start playing.
fn plays(output: &SharedOutput) -> usize {
    output
        .borrow()
        .calls
        .iter()
        .filter(|call| **call == Call::Play)
        .count()
}

#[test]
fn the_handles_are_named_by_track_number() {
    let mut harness = window(quiet(), 1000.0, egui::Theme::Dark);
    harness.run();
    for number in 1..=4 {
        harness.get_by_label(&format!("Track {number} handle"));
    }
    assert!(harness.query_by_label("Track 5 handle").is_none());
}

#[test]
fn a_move_is_one_step_that_undo_and_redo_take_back_and_forth() -> TestResult {
    let mut harness = window(quiet(), 1000.0, egui::Theme::Dark);
    harness.run();
    let before = ids(&harness);
    let first = row(&harness, 0)?.instrument.clone();
    let second = row(&harness, 1)?.instrument.clone();
    assert_ne!(first, second);
    assert!(is_off(&harness, "Undo"));
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    let after = picked(&before, &[1, 0, 2, 3]);
    assert_eq!(ids(&harness), after);
    // The instrument moves with its row.
    assert_eq!(row(&harness, 0)?.instrument, second);

    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(ids(&harness), before);
    assert_eq!(row(&harness, 0)?.instrument, first);
    assert!(is_off(&harness, "Undo"));
    harness.get_by_label("Redo").click();
    harness.run();
    assert_eq!(ids(&harness), after);
    assert!(is_off(&harness, "Redo"));
    Ok(())
}

#[test]
fn two_moves_are_two_steps() {
    let mut harness = window(quiet(), 1000.0, egui::Theme::Dark);
    harness.run();
    let before = ids(&harness);
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    press_on_handle(&mut harness, 2, egui::Key::ArrowDown);
    assert_eq!(ids(&harness), picked(&before, &[1, 2, 0, 3]));
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(ids(&harness), picked(&before, &[1, 0, 2, 3]));
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(ids(&harness), before);
}

#[test]
fn a_drag_of_a_handle_is_one_step() {
    let mut harness = tall(quiet());
    let before = ids(&harness);
    drag_handle(&mut harness, 1, 4);
    // The handle is dragged onto the handle of the last track: track 1 takes its place.
    assert_eq!(ids(&harness), picked(&before, &[1, 2, 3, 0]));
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(ids(&harness), before);
    assert!(is_off(&harness, "Undo"));
    harness.get_by_label("Redo").click();
    harness.run();
    assert_eq!(ids(&harness), picked(&before, &[1, 2, 3, 0]));
}

#[test]
fn an_open_equalizer_stays_with_its_track_when_the_track_moves() {
    let mut harness = window(quiet(), 1000.0, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Track 1 equalizer").click();
    harness.run();
    harness.get_by_label("Track 1 equalizer low");
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    // The ride is track 2 now, and its equalizer is still open; the hi-hat's is not.
    harness.get_by_label("Track 2 equalizer low");
    assert!(harness.query_by_label("Track 1 equalizer low").is_none());
    // And back again, by undo.
    harness.get_by_label("Undo").click();
    harness.run();
    harness.get_by_label("Track 1 equalizer low");
    assert!(harness.query_by_label("Track 2 equalizer low").is_none());
}

#[test]
fn the_names_of_the_controls_follow_the_new_places() -> TestResult {
    let mut harness = window(quiet(), 1000.0, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Track 2 mute").click();
    harness.run();
    assert!(row(&harness, 1)?.muted);
    press_on_handle(&mut harness, 2, egui::Key::ArrowUp);
    // The muted hi-hat is track 1 now, and so is its button.
    assert!(row(&harness, 0)?.muted);
    assert!(!row(&harness, 1)?.muted);
    harness.get_by_label("Track 1 mute").click();
    harness.run();
    assert!(!row(&harness, 0)?.muted);
    Ok(())
}

/// The names of the lanes of the overview as painted, from the top, by place and instrument.
fn lane_labels(harness: &Harness<'static, DrumApp>) -> Vec<String> {
    let instruments = Instrument::ALL.map(Instrument::name);
    texts(harness)
        .into_iter()
        .filter(|text| {
            text.split_once(' ').is_some_and(|(number, name)| {
                number.parse::<usize>().is_ok()
                    && name
                        .split_once(" · ")
                        .is_some_and(|(family, _)| instruments.contains(&family))
            })
        })
        .take(4)
        .collect()
}

#[test]
fn the_lanes_of_the_overview_follow_the_new_order_at_once() {
    let mut harness = tall(quiet());
    assert_eq!(
        lane_labels(&harness),
        [
            "1 Ride · Bow",
            "2 Hi-hat · Bow · Closed",
            "3 Snare · Centre",
            "4 Kick · RF"
        ]
    );
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    assert_eq!(
        lane_labels(&harness),
        [
            "1 Hi-hat · Bow · Closed",
            "2 Ride · Bow",
            "3 Snare · Centre",
            "4 Kick · RF"
        ]
    );
    drag_handle(&mut harness, 1, 4);
    assert_eq!(
        lane_labels(&harness),
        [
            "1 Ride · Bow",
            "2 Snare · Centre",
            "3 Kick · RF",
            "4 Hi-hat · Bow · Closed"
        ]
    );
    harness.get_by_label("Undo").click();
    harness.run();
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(
        lane_labels(&harness),
        [
            "1 Ride · Bow",
            "2 Hi-hat · Bow · Closed",
            "3 Snare · Centre",
            "4 Kick · RF"
        ]
    );
}

// ---- the keyboard, text and undo ------------------------------------------------

/// The notation texts of the rows, top to bottom.
fn notations(harness: &Harness<'static, DrumApp>) -> Vec<String> {
    harness
        .state()
        .model
        .rows
        .iter()
        .map(|row| row.notation.clone())
        .collect()
}

/// Types `text` into the notation field of track 1, which gets the keyboard first.
fn type_in_first(harness: &mut Harness<'static, DrumApp>, text: &str) {
    harness.get_by_label("Track 1 notation").click();
    harness.run();
    harness.get_by_label("Track 1 notation").type_text(text);
    harness.run();
}

#[test]
fn dragging_a_handle_takes_the_keyboard_from_a_text_field() -> TestResult {
    let mut harness = tall(quiet());
    type_in_first(&mut harness, "..");
    let typed = notations(&harness);
    let first = ids(&harness).first().copied().ok_or("no row")?;
    drag_handle(&mut harness, 1, 3);
    // The track moved, and the keyboard is on nothing at all: not in the field
    // it was in, and not on the handle either, so that Space still plays.
    assert_eq!(ids(&harness).get(2), Some(&first));
    assert!(!harness.get_by_label("Track 3 handle").is_focused());
    assert!(harness.ctx.memory(egui::Memory::focused).is_none());
    // Typing now goes to no field at all.
    harness.event(egui::Event::Text("zz".to_owned()));
    harness.run();
    let after = notations(&harness);
    let mut expected = typed;
    expected.rotate_left(1);
    assert_eq!(
        after.get(..2),
        expected.get(..2).map(<[String]>::to_vec).as_deref()
    );
    assert!(after.iter().all(|text| !text.contains('z')), "{after:?}");
    Ok(())
}

#[test]
fn space_plays_and_stops_after_a_track_was_dragged() {
    let (app, output, _host) = with_sound();
    let mut harness = tall(app);
    drag_handle(&mut harness, 1, 4);
    harness.key_press(egui::Key::Space);
    harness.run();
    assert_eq!(plays(&output), 1);
    // And it stops again.
    start_playing(&output);
    harness.run();
    harness.key_press(egui::Key::Space);
    harness.run();
    assert_eq!(output.borrow().calls.last(), Some(&Call::Stop));
}

#[test]
fn space_plays_after_a_drag_that_was_cancelled_with_escape() {
    let (app, output, _host) = with_sound();
    let mut harness = tall(app);
    let before = ids(&harness);
    let end = hold_handle(&mut harness, 1, 4);
    harness.key_press(egui::Key::Escape);
    harness.run();
    harness.drop_at(end);
    harness.run();
    assert_eq!(ids(&harness), before);
    harness.key_press(egui::Key::Space);
    harness.run();
    assert_eq!(plays(&output), 1);
}

#[test]
fn a_handle_moved_with_the_arrow_keys_keeps_the_keyboard_and_space_does_not_play() {
    let (app, output, _host) = with_sound();
    let mut harness = tall(app);
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    assert!(harness.get_by_label("Track 2 handle").is_focused());
    harness.key_press(egui::Key::Space);
    harness.run();
    assert_eq!(plays(&output), 0);
}

#[test]
fn a_move_after_typing_is_a_step_of_its_own() {
    let mut harness = tall(quiet());
    let before = ids(&harness);
    type_in_first(&mut harness, "..");
    let typed = notations(&harness);
    drag_handle(&mut harness, 1, 4);
    assert_eq!(ids(&harness), picked(&before, &[1, 2, 3, 0]));
    // One Undo takes back the move and only the move.
    assert!(!is_off(&harness, "Undo"));
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(ids(&harness), before);
    assert_eq!(notations(&harness), typed);
    // The typing is a step still to undo, and the move can be done again.
    assert!(!is_off(&harness, "Undo"));
    assert!(!is_off(&harness, "Redo"));
    harness.get_by_label("Undo").click();
    harness.run();
    assert_ne!(notations(&harness), typed);
    assert!(is_off(&harness, "Undo"));
}

#[test]
fn two_drags_one_after_the_other_are_two_steps() {
    let mut harness = tall(quiet());
    let before = ids(&harness);
    drag_handle(&mut harness, 1, 4);
    let once = ids(&harness);
    assert_eq!(once, picked(&before, &[1, 2, 3, 0]));
    drag_handle(&mut harness, 2, 4);
    assert_eq!(ids(&harness), picked(&once, &[0, 2, 3, 1]));
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(ids(&harness), once);
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(ids(&harness), before);
    assert!(is_off(&harness, "Undo"));
}

#[test]
fn undo_takes_back_a_swap_of_two_identical_tracks_and_not_the_edit_before_it() -> TestResult {
    let app = quiet_for(twins());
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Track 3 mute").click();
    harness.run();
    assert!(row(&harness, 2)?.muted);
    let before = ids(&harness);
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    assert_eq!(ids(&harness), picked(&before, &[1, 0, 2, 3]));
    // The swap is a step of its own: Undo puts the names back, and the mute stays.
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(ids(&harness), before);
    assert!(row(&harness, 2)?.muted);
    // The next Undo is the mute.
    harness.get_by_label("Undo").click();
    harness.run();
    assert!(!row(&harness, 2)?.muted);
    assert_eq!(ids(&harness), before);
    assert!(is_off(&harness, "Undo"));
    Ok(())
}

// ---- what the audio is given ---------------------------------------------------

/// A pattern whose rows differ in everything the audio is given.
fn varied() -> Result<Model, Box<dyn Error>> {
    let mut model = four_tracks();
    let rows = &mut model.rows;
    rows.first_mut().ok_or("row")?.own_bpm = Some(Tempo::new(90)?);
    rows.get_mut(1).ok_or("row")?.sound = SoundChoice::builtin(1);
    let third = rows.get_mut(2).ok_or("row")?;
    third.strip.volume = Volume::clamped(30);
    third.strip.set_eq(3, -2, 6);
    rows.get_mut(3).ok_or("row")?.muted = true;
    Ok(model)
}

/// The arrangement of the last command that sent one.
fn last_arrangement(output: &SharedOutput) -> Result<Arrangement, &'static str> {
    output
        .borrow()
        .calls
        .iter()
        .rev()
        .find_map(|call| call.arrangement().cloned())
        .ok_or("no arrangement was sent")
}

/// `before` with its tracks in the order the rows `now` are in, each kept as it was.
///
/// Built from what the audio was given before, not from the model, so it
/// says what should have stayed with each track.
fn expected_after(
    before: &Arrangement,
    names_before: &[RowId],
    model: &Model,
) -> Result<Arrangement, Box<dyn Error>> {
    let mut tracks = Vec::new();
    let mut strips = Vec::new();
    for row in &model.rows {
        let slot = names_before
            .iter()
            .position(|name| *name == row.id)
            .ok_or("a track that was not there")?;
        let track = before.pattern().tracks.get(slot).ok_or("no track")?;
        let sound = before.sound(slot).ok_or("no sound")?;
        tracks.push((track.clone(), sound.clone()));
        strips.push(before.strip(slot));
    }
    let ids = model.rows.iter().map(|row| TrackId(row.id.get())).collect();
    let own = model.rows.iter().map(|row| row.own_bpm).collect();
    Ok(Arrangement::from_tracks(tracks)?
        .with_strips(strips)
        .with_track_ids(ids)
        .with_own_tempo_tracks(model.bpm, own))
}

#[test]
fn after_a_move_the_audio_gets_the_tracks_in_the_new_order_each_as_it_was() -> TestResult {
    let (app, output, _host) = with_sound_for(varied()?);
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    let names = ids(&harness);
    let before = last_arrangement(&output)?;
    output.borrow_mut().calls.clear();

    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    press_on_handle(&mut harness, 4, egui::Key::ArrowUp);
    let order = [1, 0, 3, 2];
    assert_eq!(ids(&harness), picked(&names, &order));
    let expected = expected_after(&before, &names, &harness.state().model)?;
    // One arrangement for each move, and nothing else: no tempo, no strips by place.
    let calls = output.borrow().calls.clone();
    assert_eq!(calls.len(), 2, "{calls:?}");
    let sent = calls
        .last()
        .and_then(Call::arrangement)
        .ok_or("no arrangement")?;
    assert_eq!(sent, &expected);
    // Each slot is the track that was there before, by name.
    for (slot, was) in order.iter().enumerate() {
        let name = names.get(*was).ok_or("no name")?;
        assert_eq!(sent.track_id(slot), TrackId(name.get()));
        assert_eq!(sent.strip(slot), before.strip(*was));
        assert_eq!(sent.sound(slot), before.sound(*was));
    }
    // The muted track's silence went with it: it is the third now.
    let silent = before.strip(3);
    assert_eq!(sent.strip(2), silent);
    assert_ne!(silent, before.strip(2));
    Ok(())
}

#[test]
fn a_move_changes_what_is_sent_even_between_two_rows_that_say_the_same() -> TestResult {
    let (app, output, _host) = with_sound_for(twins());
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    let before = last_arrangement(&output)?;
    output.borrow_mut().calls.clear();
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    // The pattern is the same, but the names swapped, and the audio is told.
    let after = last_arrangement(&output)?;
    assert_eq!(after.pattern(), before.pattern());
    assert_eq!(after.track_id(0), before.track_id(1));
    assert_eq!(after.track_id(1), before.track_id(0));
    Ok(())
}

/// Plays `output`, as if Play was pressed and the audio thread answered.
fn start_playing(output: &SharedOutput) {
    output.borrow_mut().transport = Transport::Playing;
}

/// Publish the first reading after the new rate takes effect. The track
/// keeps its previous beat at the instant of the change.
fn publish_track(
    h: &mut Harness<'static, DrumApp>,
    out: &SharedOutput,
    index: usize,
    previous_beat: f64,
    shifted: bool,
) -> TestResult {
    let track = row(h, index)?;
    let mut state = out.borrow_mut();
    state.tempo = h.state().model.bpm;
    state.position = 1.0;
    state.cells = vec![fake::cell(track)];
    state.track_tempos = vec![track.own_bpm.ok_or("independent clock")?];
    state.track_positions = vec![previous_beat];
    state.shifted = shifted
        .then_some(TrackId(track.id.get()))
        .into_iter()
        .collect();
    drop(state);
    h.run();
    Ok(())
}

#[test]
fn a_move_while_playing_does_not_lose_the_alignment() -> TestResult {
    let mut model = four_tracks();
    model.set_own_bpm(0, Some(Tempo::new(80)?));
    model.set_own_bpm(2, Some(Tempo::new(130)?));
    let (app, output, _host) = with_sound_for(model);
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    start_playing(&output);
    harness.run();
    harness.get_by_label("Stop");
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    press_on_handle(&mut harness, 4, egui::Key::ArrowUp);
    assert!(!harness.state().playback.has_lost_alignment());
    assert!(
        harness
            .query_by_label_contains("after the next Play")
            .is_none()
    );
    // The same window does notice a change that does move a track against the others.
    harness
        .get_by_label("Track 4 own tempo BPM")
        .set_value_accesskit(100.0);
    harness.run();
    assert!(!harness.state().playback.has_lost_alignment());
    publish_track(&mut harness, &output, 3, 1.3, true)?;
    assert!(harness.state().playback.has_lost_alignment());
    Ok(())
}

#[test]
fn removing_a_track_with_its_own_tempo_while_playing_does_not_lose_the_alignment() -> TestResult {
    let mut model = four_tracks();
    model.set_own_bpm(0, Some(Tempo::new(80)?));
    model.set_own_bpm(2, Some(Tempo::new(130)?));
    let (app, output, _host) = with_sound_for(model);
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    start_playing(&output);
    harness.run();
    harness.get_by_label("Remove track 1").click();
    harness.run();
    assert_eq!(harness.state().model.rows.len(), 3);
    let text = harness.query_by_label_contains("after the next Play");
    assert!(text.is_none());
    Ok(())
}

#[test]
fn another_pattern_does_not_take_over_what_was_said_of_the_tempo() -> TestResult {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("own tempo.json");
    let mut model = four_tracks();
    model.set_own_bpm(0, Some(Tempo::new(80)?));
    storage::save(&path, &model)?;
    let (app, output, host) = with_sound_for(model);
    host.borrow_mut().answers = [path.clone(), path].into();
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    let says_so = |harness: &Harness<'static, DrumApp>| {
        let text = harness.query_by_label_contains("after the next Play");
        text.is_some()
    };
    start_playing(&output);
    harness.run();
    harness
        .get_by_label("Track 1 own tempo BPM")
        .set_value_accesskit(100.0);
    harness.run();
    publish_track(&mut harness, &output, 0, 0.8, true)?;
    assert!(says_so(&harness));
    // Stop alone does not line the tracks up; the next Play does.
    output.borrow_mut().transport = Transport::Stopped;
    harness.run();
    assert!(says_so(&harness));
    for button in ["Open…", "Discard changes"] {
        harness.get_by_label(button).click();
        harness.run();
    }
    assert_eq!(row(&harness, 0)?.own_bpm, Some(Tempo::new(80)?));
    assert!(!says_so(&harness));
    // A pattern that takes over while another one plays does not start at beat 0.
    start_playing(&output);
    harness.run();
    harness.get_by_label("Open…").click();
    harness.run();
    assert!(host.borrow().answers.is_empty());
    // A reading still addressing the previous pattern cannot move this one.
    assert!(!says_so(&harness));
    publish_track(&mut harness, &output, 0, 1.0, true)?;
    assert!(says_so(&harness));
    Ok(())
}

// ---- the redraw after a change of the order -------------------------------------

/// The buffer of the fake output in the tests below.
const BUFFER: Duration = Duration::from_millis(46);

/// Whether one more draw is to come for the positions in a new order.
fn looks_again(harness: &Harness<'static, DrumApp>) -> bool {
    let notes = &harness.state().playback;
    notes.look_again(std::time::Instant::now()).is_some()
}

/// A window playing at 60 bpm with the hi-hat on its own 30 bpm, every position
/// at a step, so that the next visible change is a quarter second away.
fn playing_with_own_tempo() -> Result<(Harness<'static, DrumApp>, SharedHost), Box<dyn Error>> {
    let mut model = Model {
        bpm: Tempo::new(60)?,
        ..four_tracks()
    };
    model.set_own_bpm(1, Some(Tempo::new(30)?));
    let (app, output, host) = with_sound_for(model);
    output.borrow_mut().buffer = Some(BUFFER);
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    start_playing(&output);
    harness.run();
    harness.get_by_label("Stop");
    assert_eq!(repaint_delay(&harness), Some(MAX_WAIT));
    Ok((harness, host))
}

#[test]
fn a_move_while_playing_draws_once_more_when_the_audio_has_published_the_new_order() -> TestResult {
    let (mut harness, host) = playing_with_own_tempo()?;
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    let soon = repaint_delay(&harness).ok_or("no repaint scheduled")?;
    assert!(soon <= BUFFER + FRAME_INTERVAL, "waits {soon:?}");
    // Once that moment has passed, the extra draw is done and the usual wait is back.
    fake::advance(&host, BUFFER + FRAME_INTERVAL);
    harness.run();
    assert_eq!(repaint_delay(&harness), Some(MAX_WAIT));
    assert!(!looks_again(&harness));
    Ok(())
}

#[test]
fn undoing_a_move_while_playing_draws_once_more_too() -> TestResult {
    let (mut harness, host) = playing_with_own_tempo()?;
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    fake::advance(&host, BUFFER + FRAME_INTERVAL);
    harness.run();
    harness.get_by_label("Undo").click();
    harness.run();
    let soon = repaint_delay(&harness).ok_or("no repaint scheduled")?;
    assert!(soon <= BUFFER + FRAME_INTERVAL, "waits {soon:?}");
    Ok(())
}

#[test]
fn removing_a_track_while_playing_draws_once_more_when_the_audio_has_published_the_new_order()
-> TestResult {
    let (mut harness, host) = playing_with_own_tempo()?;
    harness.get_by_label("Remove track 1").click();
    harness.run();
    let soon = repaint_delay(&harness).ok_or("no repaint scheduled")?;
    assert!(soon <= BUFFER + FRAME_INTERVAL, "waits {soon:?}");
    fake::advance(&host, BUFFER + FRAME_INTERVAL);
    harness.run();
    assert_eq!(repaint_delay(&harness), Some(MAX_WAIT));
    Ok(())
}

/// Like [`playing_with_own_tempo`], and says the output too.
fn playing_with_output()
-> Result<(Harness<'static, DrumApp>, SharedHost, SharedOutput), Box<dyn Error>> {
    let mut model = Model {
        bpm: Tempo::new(60)?,
        ..four_tracks()
    };
    model.set_own_bpm(1, Some(Tempo::new(30)?));
    let (app, output, host) = with_sound_for(model);
    output.borrow_mut().buffer = Some(BUFFER);
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    start_playing(&output);
    harness.run();
    harness.get_by_label("Stop");
    Ok((harness, host, output))
}

#[test]
fn a_step_edit_while_playing_does_not_cut_the_wait_short() -> TestResult {
    let (mut harness, _host) = playing_with_own_tempo()?;
    harness.get_by_label("Track 3 step 2: rest").click();
    harness.run();
    assert_eq!(repaint_delay(&harness), Some(MAX_WAIT));
    assert!(!looks_again(&harness));
    Ok(())
}

#[test]
fn adding_a_track_while_playing_draws_once_more() -> TestResult {
    let (mut harness, host) = playing_with_own_tempo()?;
    harness.get_by_label("Remove track 4").click();
    harness.run();
    // The removal's own extra draw is over before the track is added, so
    // what is asserted below is the addition's.
    fake::advance(&host, BUFFER + FRAME_INTERVAL);
    harness.run();
    assert!(!looks_again(&harness));
    assert_eq!(repaint_delay(&harness), Some(MAX_WAIT));
    harness.get_by_label("Add track").click();
    harness.run();
    let soon = repaint_delay(&harness).ok_or("no repaint scheduled")?;
    assert!(soon <= BUFFER + FRAME_INTERVAL, "waits {soon:?}");
    Ok(())
}

#[test]
fn the_extra_draw_waits_until_the_audio_has_taken_the_new_order() -> TestResult {
    let (mut harness, host, output) = playing_with_output()?;
    output.borrow_mut().queue = Queue::Full(1000);
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    // Refused: the audio does not have the new order, so there is nothing to wait for yet.
    assert!(!looks_again(&harness));
    assert_eq!(repaint_delay(&harness), Some(MAX_WAIT));
    // Much later than one buffer, the queue takes it: the wait counts from now.
    fake::advance(&host, Duration::from_secs(1));
    output.borrow_mut().queue = Queue::Open;
    harness.run();
    let soon = repaint_delay(&harness).ok_or("no repaint scheduled")?;
    assert!(soon <= BUFFER + FRAME_INTERVAL, "waits {soon:?}");
    // Not sooner than the audio thread publishes the new order.
    assert!(soon > BUFFER, "waits {soon:?}");
    assert!(looks_again(&harness));
    fake::advance(&host, BUFFER + FRAME_INTERVAL);
    harness.run();
    assert_eq!(repaint_delay(&harness), Some(MAX_WAIT));
    assert!(!looks_again(&harness));
    Ok(())
}

#[test]
fn a_move_that_reaches_the_audio_after_it_stopped_draws_nothing_more() -> TestResult {
    let (mut harness, host, output) = playing_with_output()?;
    output.borrow_mut().queue = Queue::Full(1000);
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    output.borrow_mut().transport = Transport::Stopped;
    harness.run();
    fake::advance(&host, Duration::from_secs(1));
    output.borrow_mut().queue = Queue::Open;
    harness.run();
    assert!(!looks_again(&harness));
    assert_eq!(repaint_delay(&harness), Some(Duration::MAX));
    Ok(())
}

#[test]
fn a_move_while_stopped_schedules_nothing() {
    let (app, _output, _host) = with_sound();
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    press_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    harness.run();
    assert_eq!(repaint_delay(&harness), Some(Duration::MAX));
    assert!(!looks_again(&harness));
}

// ---- the files --------------------------------------------------------------------

/// Chooses `action` as a menu would, answering the file dialog with `name` in
/// `directory`, lets the export run, and reads the file.
fn exported(
    app: &mut DrumApp,
    host: &SharedHost,
    directory: &std::path::Path,
    action: MenuAction,
    name: &str,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let path = directory.join(name);
    host.borrow_mut().answers.push_back(path.clone());
    app.perform(action, &egui::Context::default(), std::time::Instant::now());
    fake::run_jobs(host);
    app.collect_export();
    Ok(std::fs::read(path)?)
}

/// The samples of a WAV file.
fn samples(bytes: &[u8]) -> Result<Vec<i16>, Box<dyn Error>> {
    Ok(hound::WavReader::new(Cursor::new(bytes))?
        .samples::<i16>()
        .collect::<Result<_, _>>()?)
}

#[test]
fn the_exports_follow_the_order_of_the_rows() -> TestResult {
    let directory = tempfile::tempdir()?;
    let (mut app, host) = quiet_with_host();
    let original = app.model.pattern();
    let span = export_span(&original);
    let bpm = app.model.bpm;
    // The hi-hat is muted, so a reorder that left that behind would be heard.
    app.model.rows.get_mut(1).ok_or("row")?.muted = true;
    let midi = exported(
        &mut app,
        &host,
        directory.path(),
        MenuAction::Export(Export::Midi),
        "a.mid",
    )?;
    let wav = exported(
        &mut app,
        &host,
        directory.path(),
        MenuAction::Export(Export::Wav),
        "a.wav",
    )?;
    let svg = exported(
        &mut app,
        &host,
        directory.path(),
        MenuAction::Export(Export::Overview),
        "a.svg",
    )?;
    assert!(String::from_utf8(svg)?.contains(">2 Hi-hat · Bow · Closed</text>"));

    // The snare goes to the top, and the muted hi-hat to the bottom.
    app.model.move_row(2, 0);
    app.model.move_row(2, 3);
    let moved_midi = exported(
        &mut app,
        &host,
        directory.path(),
        MenuAction::Export(Export::Midi),
        "b.mid",
    )?;
    let moved_wav = exported(
        &mut app,
        &host,
        directory.path(),
        MenuAction::Export(Export::Wav),
        "b.wav",
    )?;
    let moved_svg = exported(
        &mut app,
        &host,
        directory.path(),
        MenuAction::Export(Export::Overview),
        "b.svg",
    )?;

    // MIDI: the tracks that are heard, in the order of the rows.
    assert_ne!(moved_midi, midi);
    let heard = Pattern {
        tracks: [2, 0, 3]
            .iter()
            .filter_map(|place| original.tracks.get(*place).cloned())
            .collect(),
    };
    assert_eq!(moved_midi, midi_bytes(&heard, bpm, span)?);
    // WAV: the same mix, with the same track silent, whatever the order.
    let (before, after) = (samples(&wav)?, samples(&moved_wav)?);
    assert_eq!(before.len(), after.len());
    assert!(before.iter().any(|sample| *sample != 0));
    for (frame, (a, b)) in before.iter().zip(&after).enumerate() {
        assert!((i32::from(*a) - i32::from(*b)).abs() <= 1, "frame {frame}");
    }
    // SVG: the lanes are named in the new order.
    let moved_svg = String::from_utf8(moved_svg)?;
    let names = [
        "1 Snare · Centre",
        "2 Ride · Bow",
        "3 Kick · RF",
        "4 Hi-hat · Bow · Closed",
    ];
    let at = |name: &str| moved_svg.find(&format!(">{name}</text>"));
    let found: Vec<_> = names.iter().map(|name| at(name)).collect();
    assert!(found.iter().all(Option::is_some), "{found:?}");
    assert!(found.windows(2).all(|pair| pair.first() < pair.get(1)));
    Ok(())
}

#[test]
fn a_faster_swing_clock_wakes_the_window_after_acceptance() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let slow = Tempo::new(20)?;
    let fast = Tempo::new(400)?;
    let mut model = four_tracks();
    model.rows.truncate(1);
    model.bpm = slow;
    model.swing = Swing::Eighth(SwingAmount::new(75).ok_or("amount")?);
    let first = model.rows.first_mut().ok_or("no track")?;
    first.step = syzygy_document::model::StepChoice::Eighth;
    let cell = fake::cell(first);
    let (app, output, host) = with_sound_for(model);
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    {
        let mut state = output.borrow_mut();
        state.buffer = Some(BUFFER);
        state.transport = Transport::Playing;
        state.position = 0.6;
        state.tempo = slow;
        state.cells = vec![cell];
        state.track_tempos = vec![slow];
        state.steps = vec![syzygy_engine::StepDuration::EIGHTH.swung(harness.state().model.swing)];
        state.queue = Queue::Full(100);
    }
    harness.state_mut().model.bpm = fast;
    harness.run();
    assert_eq!(repaint_delay(&harness), Some(MAX_WAIT));
    fake::advance(&host, MAX_WAIT);
    output.borrow_mut().queue = Queue::Open;
    harness.run();
    let soon = repaint_delay(&harness).ok_or("no repaint")?;
    assert!(soon <= BUFFER + FRAME_INTERVAL, "waits {soon:?}");
    // Publication overlaps the scheduled read. The last complete
    // reading still has the old rate and no change deadline.
    fake::advance(&host, BUFFER + FRAME_INTERVAL);
    output.borrow_mut().cached = true;
    harness.run();
    assert_eq!(repaint_delay(&harness), Some(FRAME_INTERVAL));
    output.borrow_mut().cached = false;
    output.borrow_mut().tempo = fast;
    output.borrow_mut().track_tempos = vec![fast];
    fake::advance(&host, FRAME_INTERVAL);
    harness.run();
    assert!(!looks_again(&harness));
    assert_eq!(
        repaint_delay(&harness),
        Some(BUFFER + Duration::from_micros(22_500))
    );
    Ok(())
}

#[test]
fn the_window_looks_again_when_the_new_swing_grid_reaches_the_speakers() -> TestResult {
    use syzygy_document::model::StepChoice;
    use syzygy_engine::{StepDuration, Swing, SwingAmount};
    let mut model = four_tracks();
    model.rows.truncate(1);
    model.bpm = Tempo::new(120)?;
    let swing = Swing::Sixteenth(SwingAmount::DEFAULT);
    model.swing = swing;
    let first_row = model.rows.first_mut().ok_or("row")?;
    first_row.step = StepChoice::Quarter;
    let cell = fake::cell(first_row);
    let (app, output, host) = with_sound_for(model);
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    let delay = Duration::from_millis(50);
    {
        let mut state = output.borrow_mut();
        state.transport = Transport::Playing;
        state.buffer = Some(BUFFER);
        state.latency = Some(delay);
        state.position = 0.25;
        state.cells = vec![cell];
        state.steps = vec![StepDuration::QUARTER];
    }
    harness.get_by_label("Track 1 step duration").click();
    harness.run();
    harness.get_by_label("1/16").click();
    harness.run();
    let first = BUFFER + FRAME_INTERVAL;
    assert!(repaint_delay(&harness).ok_or("first draw")? <= first);
    fake::advance(&host, first);
    // The device has taken the edit but the listener is still on the old grid.
    // A command accepted just after a callback takes effect at 46 ms.
    // The change is heard at 96 ms, so the 92 ms callback is still on the
    // old grid. The first reading with the new grid is at 138 ms.
    output.borrow_mut().position += 2.0 * BUFFER.as_secs_f64();
    output.borrow_mut().grid_change = Some(delay);
    harness.run();
    let next = repaint_delay(&harness).ok_or("second draw")?;
    assert!(
        first + next >= 3 * BUFFER && next <= BUFFER + delay,
        "waits {next:?}"
    );
    fake::advance(&host, next);
    output.borrow_mut().position += 4.0 * BUFFER.as_secs_f64();
    output.borrow_mut().grid_change = None;
    output.borrow_mut().steps = vec![StepDuration::SIXTEENTH.swung(swing)];
    harness.run();
    assert!(!looks_again(&harness));
    let app = harness.state();
    let heard = app.heard_position().ok_or("position")?;
    assert_eq!(heard.playhead_step(0, row(&harness, 0)?), 1);
    Ok(())
}

#[test]
fn a_faster_count_in_gets_a_new_reading_when_the_queue_opens() -> TestResult {
    let slow = Tempo::new(20)?;
    let fast = Tempo::new(400)?;
    for replace in [false, true] {
        let mut model = four_tracks();
        model.rows.truncate(1);
        model.bpm = slow;
        model.swing = syzygy_engine::Swing::Sixteenth(syzygy_engine::SwingAmount::DEFAULT);
        let cell = fake::cell(model.rows.first().ok_or("no track")?);
        let (app, output, host) = with_sound_for(model);
        let mut harness = window(app, 1000.0, egui::Theme::Dark);
        harness.run();
        {
            let mut state = output.borrow_mut();
            state.buffer = Some(BUFFER);
            state.transport = Transport::CountingIn;
            state.start = -4.0;
            state.position = -0.5;
            state.tempo = slow;
            state.cells = vec![cell];
            state.track_tempos = vec![slow];
            state.queue = Queue::Full(100);
        }
        if replace {
            let mut next = four_tracks();
            next.bpm = fast;
            harness
                .state_mut()
                .replace_pattern(next, syzygy_document::save_point::SavePoint::Recovered);
        } else {
            harness.state_mut().model.bpm = fast;
        }
        harness.run();
        assert_eq!(repaint_delay(&harness), Some(MAX_WAIT));
        fake::advance(&host, MAX_WAIT);
        {
            let mut state = output.borrow_mut();
            state.queue = Queue::Open;
            state.position += 0.25 / 3.0;
        }
        harness.run();
        let soon = repaint_delay(&harness).ok_or("no repaint")?;
        assert_eq!(harness.state().audio.accepted_tempo(), Some(fast));
        assert!(
            soon <= BUFFER + FRAME_INTERVAL,
            "waits {soon:?}, expected max {:?}",
            BUFFER + FRAME_INTERVAL
        );
    }
    Ok(())
}

#[test]
fn a_tempo_edit_during_the_count_in_rechecks_before_the_first_beat() -> TestResult {
    let mut m = four_tracks();
    m.bpm = Tempo::new(20)?;
    let (app, out, _) = with_sound_for(m);
    let mut h = window(app, 1000.0, egui::Theme::Dark);
    h.run();
    {
        let mut s = out.borrow_mut();
        s.tempo = Tempo::new(20)?;
        s.buffer = Some(BUFFER);
        s.transport = Transport::CountingIn;
        s.start = -4.;
        s.position = -0.5;
    }
    h.run();
    h.get_by_label("Tempo in beats per minute")
        .set_value_accesskit(400.0);
    h.run();
    assert!(out.borrow().calls.contains(&Call::Tempo(400)));
    let wait = repaint_delay(&h).ok_or("wait")?;
    assert!(wait <= BUFFER + FRAME_INTERVAL, "waits {wait:?}");
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CountEdit {
    Grid,
    Own,
    UndoOwn,
    Master,
}

fn edit_across_count(edit: CountEdit) -> TestResult {
    use syzygy_document::model::StepChoice;
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = four_tracks();
    model.rows.truncate(1);
    let own = edit != CountEdit::Grid;
    let bpm = Tempo::new(if own { 20 } else { 200 })?;
    model.bpm = bpm;
    model.swing = Swing::Sixteenth(SwingAmount::DEFAULT);
    let first = model.rows.first_mut().ok_or("row")?;
    first.step = StepChoice::Quarter;
    first.own_bpm = own.then_some(bpm);
    let cell = fake::cell(first);
    let (app, out, host) = with_sound_for(model);
    let mut h = window(app, 1000.0, egui::Theme::Dark);
    h.run();
    {
        let mut state = out.borrow_mut();
        state.buffer = Some(BUFFER);
        state.transport = Transport::CountingIn;
        state.start = -4.0;
        state.position = -0.5;
        state.tempo = bpm;
        state.cells = vec![cell];
        state.track_tempos = vec![bpm];
        state.steps = vec![syzygy_engine::StepDuration::QUARTER];
        state.queue = if edit == CountEdit::Master {
            Queue::FullAfter(1)
        } else {
            Queue::Full(100)
        };
        state.calls.clear();
    }
    match edit {
        CountEdit::Own | CountEdit::UndoOwn => {
            h.get_by_label("Track 1 own tempo BPM")
                .set_value_accesskit(400.0);
            h.run();
            assert_eq!(row(&h, 0)?.own_bpm, Some(Tempo::new(400)?));
            if edit == CountEdit::UndoOwn {
                h.get_by_label("Undo").click();
                h.run();
                assert_eq!(row(&h, 0)?.own_bpm, Some(bpm));
            }
        }
        CountEdit::Grid => {
            h.get_by_label("Track 1 step duration").click();
            h.run();
            h.get_by_label("1/16").click();
            h.run();
        }
        CountEdit::Master => {
            h.get_by_label("Tempo in beats per minute")
                .set_value_accesskit(80.0);
            h.step();
            assert_eq!(h.state().audio.accepted_tempo(), Some(bpm));
        }
    }
    assert!(!h.state().playback.has_lost_alignment());
    assert_eq!(
        out.borrow()
            .calls
            .iter()
            .filter_map(Call::arrangement)
            .count(),
        usize::from(edit == CountEdit::Master)
    );
    fake::advance(&host, Duration::from_secs_f64(30.0 / f64::from(bpm.bpm())));
    {
        let mut state = out.borrow_mut();
        state.position = 0.0;
        state.transport = Transport::Playing;
        state.queue = Queue::Open;
    }
    h.run();
    assert_eq!(
        out.borrow()
            .calls
            .iter()
            .filter_map(Call::arrangement)
            .count(),
        1
    );
    if edit == CountEdit::Master {
        assert_eq!(h.state().audio.accepted_tempo(), Some(Tempo::new(80)?));
    }
    if edit != CountEdit::UndoOwn {
        let wait = repaint_delay(&h).ok_or("no repaint")?;
        assert!(wait <= BUFFER + FRAME_INTERVAL, "waits {wait:?}");
    }
    assert!(!h.state().playback.has_lost_alignment());
    if own {
        publish_track(&mut h, &out, 0, 1.0, edit != CountEdit::UndoOwn)?;
    }
    assert_eq!(
        h.state().playback.has_lost_alignment(),
        matches!(edit, CountEdit::Own | CountEdit::Master)
    );
    Ok(())
}

#[test]
fn a_grid_edit_queued_across_count_in_gets_a_fresh_reading() -> TestResult {
    edit_across_count(CountEdit::Grid)
}

#[test]
fn an_own_tempo_edit_queued_across_count_in_changes_alignment() -> TestResult {
    edit_across_count(CountEdit::Own)
}

#[test]
fn undoing_an_edit_queued_across_count_in_keeps_alignment() -> TestResult {
    edit_across_count(CountEdit::UndoOwn)
}

#[test]
fn a_master_edit_queued_across_count_in_can_arrive_after_its_tracks() -> TestResult {
    edit_across_count(CountEdit::Master)
}

#[test]
fn a_refused_count_cancellation_wakes_the_window_when_accepted() -> TestResult {
    for then in [None, Some(Transport::Playing)] {
        retry_cancellation(then)?;
    }
    Ok(())
}

fn retry_cancellation(then: Option<Transport>) -> TestResult {
    let mut model = four_tracks();
    model.rows.truncate(1);
    model.bpm = Tempo::new(20)?;
    model.rows.first_mut().ok_or("row")?.own_bpm = Some(Tempo::new(400)?);
    let (mut app, out, host) = with_sound_for(model);
    app.settings.metronome.beats_per_bar = syzygy_engine::BeatsPerBar::new(3).ok_or("bar")?;
    let mut h = window(app, 1000.0, egui::Theme::Dark);
    h.run();
    h.get_by_label("Metronome").click();
    h.run();
    {
        let mut state = out.borrow_mut();
        assert!(
            state
                .calls
                .iter()
                .any(|c| matches!(c, Call::Metronome(Some(_))))
        );
        state.buffer = Some(BUFFER);
        state.transport = Transport::CountingIn;
        state.start = -3.0;
        state.position = -2.5;
        state.tempo = Tempo::new(20)?;
        state.queue = Queue::Full(100);
        state.calls.clear();
    }
    h.get_by_label("Metronome").click();
    h.run();
    assert_eq!(out.borrow().calls, []);
    assert!(h.query_by_label("Last bar · 1").is_some());
    fake::advance(&host, Duration::from_millis(100));
    // The callback may cancel the count before the next transport read.
    out.borrow_mut().then = then;
    out.borrow_mut().queue = Queue::Open;
    h.run();
    assert_eq!(out.borrow().calls, [Call::Metronome(None)]);
    // A previous click can still be on its way after cancellation.
    assert!(h.query_by_label("Last bar · 1").is_some());
    let wait = repaint_delay(&h).ok_or("no repaint")?;
    assert!(wait <= BUFFER + FRAME_INTERVAL, "waits {wait:?}");
    assert!(!h.state().playback.has_lost_alignment());
    Ok(())
}

#[test]
fn a_refused_own_tempo_change_keeps_alignment_until_heard() -> TestResult {
    let (mut h, host, out) = playing_with_output()?;
    out.borrow_mut().calls.clear();
    out.borrow_mut().queue = Queue::Full(100);
    h.get_by_label("Track 2 own tempo BPM")
        .set_value_accesskit(400.0);
    h.run();
    assert_eq!(row(&h, 1)?.own_bpm, Some(Tempo::new(400)?));
    assert_eq!(out.borrow().calls, []);
    assert!(!h.state().playback.has_lost_alignment());
    fake::advance(&host, Duration::from_millis(100));
    out.borrow_mut().queue = Queue::Open;
    h.run();
    assert!(!h.state().playback.has_lost_alignment());
    publish_track(&mut h, &out, 1, 0.5, true)?;
    assert!(h.state().playback.has_lost_alignment());
    assert_eq!(
        out.borrow()
            .calls
            .iter()
            .filter_map(Call::arrangement)
            .count(),
        1
    );
    Ok(())
}

#[test]
fn an_edit_accepted_after_the_downbeat_drain_can_shift_a_track() -> TestResult {
    let mut model = four_tracks();
    let master = Tempo::new(120)?;
    let own = Tempo::new(240)?;
    model.bpm = master;
    model.rows.truncate(1);
    let first = model.rows.first_mut().ok_or("no row")?;
    first.own_bpm = Some(master);
    first.step = syzygy_document::model::StepChoice::Quarter;
    let cell = fake::cell(first);
    let (app, out, host) = with_sound_for(model);
    let mut h = window(app, 1000.0, egui::Theme::Dark);
    h.run();
    {
        let mut s = out.borrow_mut();
        s.buffer = Some(Duration::from_nanos(5_333_333));
        s.transport = Transport::CountingIn;
        s.start = -4.0;
        s.position = 0.0;
        s.tempo = master;
        s.cells = vec![cell];
        s.track_tempos = vec![master];
        s.steps = vec![syzygy_engine::StepDuration::QUARTER];
        s.calls.clear();
    }
    h.get_by_label("Track 1 own tempo BPM")
        .set_value_accesskit(240.0);
    h.run();
    assert_eq!(row(&h, 0)?.own_bpm, Some(own));
    assert_eq!(
        out.borrow()
            .calls
            .iter()
            .filter_map(Call::arrangement)
            .count(),
        1
    );
    for frames in [512u32, 2400, 24000] {
        fake::advance(&host, Duration::from_millis(50));
        {
            let mut s = out.borrow_mut();
            s.transport = Transport::Playing;
            s.position = f64::from(frames) / 24000.0;
            s.track_tempos = vec![own];
            s.shifted = vec![cell.0];
            s.track_positions = vec![f64::from(2 * frames - 256) / 24000.0];
        }
        h.run();
    }
    let clock = h.state().heard_position().ok_or("no reading")?;
    assert!((clock.of_track(0) - 2.0 * clock.beats).abs() > 0.01);
    assert!(
        h.state().playback.has_lost_alignment(),
        "master {} own {}",
        clock.beats,
        clock.of_track(0)
    );
    Ok(())
}

#[test]
fn a_retry_of_the_same_master_across_the_downbeat_keeps_alignment() -> TestResult {
    let model = four_tracks();
    let mut next = model.clone();
    next.set_own_bpm(0, Some(Tempo::new(72)?));
    next.master.volume = Volume::clamped(40);
    let bpm = model.bpm;
    let (mut app, out, host) = with_sound_for(model);
    app.settings.metronome.on = true;
    let mut h = window(app, 1000.0, egui::Theme::Dark);
    h.run();
    assert_eq!(h.state().audio.accepted_tempo(), Some(bpm));
    {
        let mut state = out.borrow_mut();
        state.buffer = Some(BUFFER);
        state.transport = Transport::CountingIn;
        state.start = -4.0;
        state.position = -0.5;
        state.tempo = bpm;
        state.queue = Queue::Full(1);
        state.calls.clear();
    }
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("another.json");
    storage::save(&path, &next)?;
    host.borrow_mut().answers = [path].into();
    h.get_by_label("Open…").click();
    h.step();
    assert_eq!(h.state().model.bpm, bpm);
    assert_eq!(row(&h, 0)?.own_bpm, Some(Tempo::new(72)?));
    assert_eq!(out.borrow().calls, []);
    assert_eq!(out.borrow().queue, Queue::Open);
    assert_eq!(h.state().audio.accepted_tempo(), Some(bpm));
    assert!(!h.state().playback.has_lost_alignment());
    fake::advance(&host, Duration::from_secs_f64(30.0 / f64::from(bpm.bpm())));
    {
        let mut state = out.borrow_mut();
        state.position = 0.02;
        state.transport = Transport::Playing;
    }
    h.run();
    assert_eq!(h.state().audio.accepted_tempo(), Some(bpm));
    assert!(matches!(
        out.borrow().calls.as_slice(),
        [Call::OpenPattern(mix, sent, master)]
            if *sent == bpm.bpm()
                && *mix.pattern() == h.state().model.pattern()
                && *master == next.master.to_settings()
    ));
    assert!(
        !h.state().playback.has_lost_alignment(),
        "unchanged master {} BPM",
        bpm.bpm()
    );
    Ok(())
}
