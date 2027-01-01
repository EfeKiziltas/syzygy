//! The window used without a mouse: where the keyboard is, whether that can be
//! seen, and where it goes when what it was on is gone.

use std::error::Error;
use std::sync::Arc;

use eframe::egui::{self, Key};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use syzygy_document::model::{Model, SoundChoice, StepChoice, TrackRow};
use syzygy_engine::Instrument;

use super::test_support::{delayed_value, glide, quiet_for, with_menu, with_model};
use super::ui_tests::{in_sight, row, window};
use super::{DrumApp, MenuAction, Section};
use crate::fake;
use crate::{MIN_SIZE, OPENING_SIZE};
use syzygy_document::fixtures::{four_tracks, shaker};

type TestResult = Result<(), Box<dyn Error>>;
type Shown = Harness<'static, DrumApp>;

fn shown(model: Model) -> Shown {
    let mut harness = window(quiet_for(model), 1000.0, egui::Theme::Dark);
    harness.run();
    harness
}

/// The name and the place of the control that the keyboard is on.
fn focused(harness: &Shown) -> Option<(String, egui::Rect)> {
    let mut nodes = harness.root().children_recursive();
    nodes.find_map(|node| {
        let control = node.accesskit_node();
        let name = control.label().filter(|_| control.is_focused())?;
        Some((name, node.rect()))
    })
}

fn focused_name(harness: &Shown) -> Option<String> {
    focused(harness).map(|(name, _)| name)
}

fn press(harness: &mut Shown, key: Key) {
    harness.key_press(key);
    harness.run();
}

/// Presses `key` until the keyboard is on the control called `name`.
fn go_to(harness: &mut Shown, key: Key, name: &str) -> TestResult {
    for _ in 0..200 {
        press(harness, key);
        if focused_name(harness).as_deref() == Some(name) {
            return Ok(());
        }
    }
    Err(format!("the keyboard never comes to {name}").into())
}

/// Opens the list called `list` with the space bar.
fn open(harness: &mut Shown, list: &str) {
    harness.get_by_label(list).focus();
    harness.run();
    press(harness, Key::Space);
    assert!(egui::Popup::is_any_open(&harness.ctx), "{list}");
}

const LISTS: [(&str, &str); 11] = [
    ("Pattern swing", "Straight (50%)"),
    ("Pattern swing", "1/8 shuffle · triplet feel (2:1)"),
    ("Track 1 swing", "Follow pattern"),
    ("Track 1 swing", "1/16 swing"),
    ("Track 1 limb", "Right hand"),
    ("Track 1 instrument", "Cowbell"),
    ("Track 1 instrument", "Make my own Ride…"),
    ("Track 1 sound", "Ride · Bell · Clear"),
    ("Track 1 step duration", "1/8"),
    ("Track 1 step duration", "Tuplet"),
    ("Track 1 sound", "Load WAV…"),
];

#[test]
fn a_list_closes_when_something_is_picked_and_the_keyboard_is_on_it_again() -> TestResult {
    for (list, item) in LISTS {
        for key in [Key::Tab, Key::ArrowDown] {
            let mut harness = shown(four_tracks());
            open(&mut harness, list);
            go_to(&mut harness, key, item)?;
            press(&mut harness, Key::Enter);
            assert!(!egui::Popup::is_any_open(&harness.ctx), "{item}");
            assert_eq!(focused_name(&harness).as_deref(), Some(list), "{item}");
        }
        // As a screen reader does it.
        let mut harness = shown(four_tracks());
        open(&mut harness, list);
        harness.get_by_label(item).click_accesskit();
        harness.run();
        assert!(!egui::Popup::is_any_open(&harness.ctx), "{item}");
    }
    Ok(())
}

#[test]
fn a_new_instrument_that_was_picked_by_key_has_the_keyboard() -> TestResult {
    let mut harness = shown(four_tracks());
    harness.set_size(MIN_SIZE);
    open(&mut harness, "New instrument");
    go_to(&mut harness, Key::Tab, "Tom presets")?;
    press(&mut harness, Key::Enter);
    go_to(&mut harness, Key::Tab, "Tom · High · Centre")?;
    press(&mut harness, Key::Enter);
    let (name, handle) = focused(&harness).ok_or("nowhere")?;
    assert_eq!(name, "Track 5 handle");
    assert!(harness.ctx.content_rect().contains_rect(handle), "{handle}");
    // Its panel comes on the way down.
    go_to(&mut harness, Key::Tab, "Track 5 instrument name")
}

/// Turns the wheel of the mouse over the list, up if `points` are negative.
fn scroll_down(harness: &mut Harness<'static, DrumApp>, points: f32) {
    harness.hover_at(egui::pos2(500.0, 400.0));
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -points),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Wheel,
    });
    harness.run_steps(8);
}

/// The ways to an instrument of one's own: the list, what is picked, and the
/// track that has it then. The third track plays one that somebody made.
const MAKERS: [(&str, &str, usize); 3] = [
    ("New instrument", "Tom · High · Centre", 5),
    ("Track 4 instrument", "Make my own Kick…", 4),
    ("Track 3 instrument", "Make a copy of Shaker…", 3),
];

#[test]
fn an_instrument_that_is_made_without_the_mouse_is_shown_as_far_as_it_fits() -> TestResult {
    let mut model = four_tracks();
    let third = model.rows.get_mut(2).ok_or("no track")?;
    third.set_instrument(Arc::new(shaker()?));
    // Whether there is room for the whole card in a window of this size.
    let sizes = [(OPENING_SIZE, true), (MIN_SIZE, false)];
    let ways = MAKERS
        .iter()
        .flat_map(|maker| sizes.map(|size| (maker, size)));
    for ((list, item, track), (size, fits)) in ways {
        for by_screen_reader in [false, true] {
            let mut harness = shown(model.clone());
            glide(&harness, 0.4);
            harness.set_size(size);
            open(&mut harness, list);
            if *list == "New instrument" {
                if by_screen_reader {
                    harness.get_by_label("Tom presets").click_accesskit();
                    harness.run();
                } else {
                    go_to(&mut harness, Key::Tab, "Tom presets")?;
                    press(&mut harness, Key::Enter);
                }
            }
            if by_screen_reader {
                harness.get_by_label(item).click_accesskit();
                harness.run();
            } else {
                go_to(&mut harness, Key::Tab, item)?;
                press(&mut harness, Key::Enter);
            }
            for (part, seen) in [("handle", true), ("done with the instrument", fits)] {
                let part = format!("Track {track} {part}");
                assert_eq!(
                    in_sight(&harness, &part),
                    seen,
                    "{part} {size} {by_screen_reader}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn a_card_that_is_taller_than_the_list_is_shown_from_its_top() {
    let mut harness = shown(four_tracks());
    harness.set_size(MIN_SIZE);
    harness.run();
    let list = "Track 2 instrument";
    harness.get_by_label(list).focus();
    harness.run();
    // Now the list of the track is just out of sight and its steps are not.
    let past = harness.get_by_label(list).rect().bottom()
        - harness.get_by_label("Track 1 handle").rect().top();
    scroll_down(&mut harness, past + 24.0);
    assert!(!in_sight(&harness, list));
    assert!(in_sight(&harness, "Track 2 step 1: accent"));
    harness.get_by_label(list).click_accesskit();
    harness.run();
    let item = "Make my own Hi-hat…";
    harness.get_by_label(item).click_accesskit();
    harness.run();
    assert!(in_sight(&harness, list));
    assert_eq!(focused_name(&harness).as_deref(), Some(list));
}

#[test]
fn a_copy_that_is_made_below_the_window_is_shown_with_its_whole_card() -> TestResult {
    let mut model = four_tracks();
    model.add_row();
    model.add_row();
    let sixth = model.rows.last_mut().ok_or("no track")?;
    sixth.set_instrument(Arc::new(shaker()?));
    let mut harness = shown(model);
    glide(&harness, 1.0);
    harness.set_size(OPENING_SIZE);
    let list = "Track 6 instrument";
    harness.get_by_label(list).focus();
    harness.run_steps(8);
    scroll_down(&mut harness, -400.0);
    assert!(!in_sight(&harness, list));
    press(&mut harness, Key::Space);
    go_to(&mut harness, Key::Tab, "Make a copy of Shaker…")?;
    harness.key_press(Key::Enter);
    harness.run_steps(8);
    // Not only the list, which the keyboard is on again.
    assert_eq!(focused_name(&harness).as_deref(), Some(list));
    assert!(in_sight(&harness, "Track 6 done with the instrument"));
    Ok(())
}

#[test]
fn a_text_field_stays_under_the_mouse_that_is_pressed_on_it() {
    let mut harness = shown(four_tracks());
    harness.set_size(MIN_SIZE);
    harness.run();
    let notation = "Track 3 notation";
    let screen = harness.ctx.content_rect();
    // Its lower half is below the window. The place of a control is what is seen of it.
    let whole = harness.get_by_label(notation).rect();
    let below = whole.center().y - screen.bottom();
    scroll_down(&mut harness, below);
    let field = harness.get_by_label(notation).rect();
    assert!(field.height() < whole.height(), "{field}");
    let start = field.center();
    harness.hover_at(start);
    harness.step();
    harness.drag_at(start);
    harness.run_steps(3);
    assert_eq!(focused_name(&harness).as_deref(), Some(notation));
    assert_eq!(harness.get_by_label(notation).rect(), field);
}

#[test]
fn a_new_instrument_that_was_clicked_leaves_the_keyboard_alone() {
    let mut harness = shown(four_tracks());
    harness.set_size(egui::vec2(1000.0, 1200.0));
    harness.run();
    for label in ["New instrument", "Tom presets", "Tom · High · Centre"] {
        harness.get_by_label(label).click();
        harness.run();
    }
    assert!(harness.query_by_label("Track 5 instrument name").is_some());
    assert_eq!(focused_name(&harness), None);
}

#[test]
fn what_has_no_room_left_cannot_be_pressed() -> TestResult {
    let mut model = four_tracks();
    let disabled = |model: &Model, name: &str| {
        let harness = shown(model.clone());
        harness.get_by_label(name).accesskit_node().is_disabled()
    };
    let more = "Track 1 longer cell";
    assert!(!disabled(&model, "Add track"));
    assert!(!disabled(&model, "New instrument"));
    assert!(!disabled(&model, more));
    while model.add_row().is_some() {}
    let first = model.rows.first_mut().ok_or("no track")?;
    let cell = "X".repeat(syzygy_document::model::MAX_CELL_LEN).parse()?;
    *first = TrackRow::from_cell(Instrument::Kick, cell, StepChoice::Eighth);
    assert!(disabled(&model, "Add track"));
    assert!(disabled(&model, "New instrument"));
    assert!(disabled(&model, more));
    Ok(())
}

#[test]
fn the_lists_of_an_instrument_close_too() -> TestResult {
    let mut model = four_tracks();
    model.make_instrument(0, &|_| false);
    let id = model.rows.first().ok_or("no track")?.id;
    let mut harness = shown(model);
    Section::Instrument.set_open(&harness.ctx, id, true);
    harness.run();
    for (list, item) in [
        ("Track 1 load preset", "Tom · Mid · Centre"),
        ("Track 1 MIDI export note", "56 Cowbell"),
    ] {
        open(&mut harness, list);
        if list == "Track 1 load preset" {
            harness.get_by_label("Tom presets").click_accesskit();
            harness.run();
        }
        harness.get_by_label(item).click_accesskit();
        harness.run();
        assert!(!egui::Popup::is_any_open(&harness.ctx), "{item}");
        assert_eq!(focused_name(&harness).as_deref(), Some(list));
    }
    let made = row(&harness, 0)?.instrument.made().ok_or("not made")?;
    assert_eq!(made.sounds.get(0).key.number(), 56);
    assert_eq!(made.sounds.get(0).design.kind(), "drum");
    Ok(())
}

#[test]
fn escape_leaves_a_list_and_the_mouse_leaves_the_keyboard_alone() -> TestResult {
    let mut harness = shown(four_tracks());
    open(&mut harness, "Track 3 instrument");
    go_to(&mut harness, Key::Tab, "Cowbell")?;
    press(&mut harness, Key::Escape);
    assert!(!egui::Popup::is_any_open(&harness.ctx));
    let name = focused_name(&harness);
    assert_eq!(name.as_deref(), Some("Track 3 instrument"));

    // Opened with the mouse, it leaves the space bar to Play.
    harness.ctx.memory_mut(egui::Memory::stop_text_input);
    harness.get_by_label("Track 3 instrument").click();
    harness.run();
    assert!(egui::Popup::is_any_open(&harness.ctx));
    press(&mut harness, Key::Escape);
    assert!(!egui::Popup::is_any_open(&harness.ctx));
    assert_eq!(focused_name(&harness), None);

    // After a click the space bar is for Play, not for the list.
    for second in ["Cowbell", "Track 1 instrument"] {
        let mut harness = shown(four_tracks());
        for label in ["Track 1 instrument", second] {
            harness.get_by_label(label).click();
            harness.run();
        }
        assert!(!egui::Popup::is_any_open(&harness.ctx), "{second}");
        assert_eq!(focused_name(&harness), None, "{second}");
    }
    Ok(())
}

#[test]
fn a_track_removed_by_a_key_leaves_the_keyboard_on_the_next_one() {
    let mut harness = shown(four_tracks());
    for (remove, next) in [
        ("Remove track 2", Some("Track 2 handle")),
        ("Remove track 3", Some("Track 2 handle")),
        ("Remove track 1", Some("Track 1 handle")),
        ("Remove track 1", None),
    ] {
        harness.get_by_label(remove).focus();
        harness.run();
        press(&mut harness, Key::Enter);
        assert_eq!(focused_name(&harness).as_deref(), next, "{remove}");
    }
    assert_eq!(harness.state().model.rows.len(), 0);
    // A click does not put it anywhere.
    let mut harness = shown(four_tracks());
    harness.get_by_label("Remove track 2").click();
    harness.run();
    assert_eq!(focused_name(&harness), None);
}

#[test]
fn the_keyboard_can_be_seen_on_every_control() -> TestResult {
    let mut model = four_tracks();
    model.rows.truncate(1);
    let mut harness = shown(model);
    let mut names = Vec::new();
    loop {
        press(&mut harness, Key::Tab);
        let name = focused_name(&harness).ok_or("nowhere")?;
        // Once around the window. A slider and its number have one name.
        if names.first() == Some(&name) {
            break;
        }
        names.push(name);
    }
    assert!(names.len() > 25, "{names:?}");
    let drawn = |harness: &Shown| format!("{:?}", harness.output().shapes);
    names.dedup();
    for name in names {
        harness.ctx.memory_mut(egui::Memory::stop_text_input);
        harness.run();
        let without = drawn(&harness);
        let control = harness.get_all_by_label(&name).next();
        control.ok_or("it is gone")?.focus();
        harness.run();
        assert!(drawn(&harness) != without, "{name} looks the same");
    }
    Ok(())
}

#[test]
fn the_keyboard_never_goes_out_of_sight() -> TestResult {
    let mut model = four_tracks();
    for _ in 0..4 {
        model.add_row();
    }
    model.set_length(0, 32);
    let first = model.rows.first_mut().ok_or("no track")?;
    first.step = StepChoice::Quarter;
    let mut harness = shown(model);
    let top = harness.get_by_label("Master volume").rect().bottom();
    let mut seen = 0;
    for _ in 0..260 {
        press(&mut harness, Key::Tab);
        let (name, place) = focused(&harness).ok_or("nowhere")?;
        if name.starts_with("Track") {
            seen += 1;
            let shown = egui::Rect::from_min_max(egui::pos2(0.0, top), egui::pos2(1000.0, 640.0));
            assert!(shown.contains_rect(place), "{name} is at {place:?}");
        }
    }
    assert!(seen > 200, "{seen}");
    Ok(())
}

#[test]
fn a_button_that_goes_away_leaves_the_keyboard_near_it() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut made = shaker()?;
    made.sounds.add_like(0);
    made.sounds.add_file("/nothing.wav".into(), 0);
    let mut model = four_tracks();
    let first = model.rows.first_mut().ok_or("no track")?;
    first.set_instrument(Arc::new(made));
    let id = first.id;
    model.set_sound(0, SoundChoice::builtin(2));
    let host = fake::host([]);
    host.borrow_mut().data_folder = Some(folder.path().to_owned());
    let mut harness = window(with_model(host, model), 1000.0, egui::Theme::Dark);
    Section::Instrument.set_open(&harness.ctx, id, true);
    harness.run();
    for (button, next) in [
        ("Track 1 use the knobs instead", "Track 1 sound nothing"),
        ("Track 1 remove the sound", "Track 1 sound Dry 2"),
        ("Track 1 save to my instruments", "Track 1 sound Dry 2"),
        ("Track 1 done with the instrument", "Track 1 handle"),
    ] {
        harness.get_by_label(button).focus();
        harness.run();
        press(&mut harness, Key::Enter);
        assert_eq!(focused_name(&harness).as_deref(), Some(next), "{button}");
        if button.ends_with("instead") {
            let made = row(&harness, 0)?.instrument.made().ok_or("not made")?;
            assert_eq!(made.sounds.get(2).file, None);
        }
    }
    // The track plays a file of its own, so none of the sounds is chosen.
    let model = &mut harness.state_mut().model;
    model.set_sound(0, SoundChoice::file("/own.wav".into()));
    Section::Instrument.set_open(&harness.ctx, id, true);
    harness.run();
    harness
        .get_by_label("Track 1 remove from my instruments")
        .focus();
    harness.run();
    press(&mut harness, Key::Enter);
    assert_eq!(focused_name(&harness).as_deref(), Some("Track 1 handle"));
    harness
        .state_mut()
        .model
        .set_sound(0, SoundChoice::builtin(0));
    // The mouse does not move it.
    harness.ctx.memory_mut(egui::Memory::stop_text_input);
    for button in [
        "save to my instruments",
        "remove the sound",
        "done with the instrument",
    ] {
        harness.run();
        harness.get_by_label(&format!("Track 1 {button}")).click();
        harness.run();
        assert_eq!(focused_name(&harness), None, "{button}");
    }
    Ok(())
}

#[test]
fn going_through_a_long_list_leaves_the_tracks_where_they_are() -> TestResult {
    let mut model = four_tracks();
    let third = model.rows.get_mut(2).ok_or("no track")?;
    third.set_instrument(Arc::new(shaker()?));
    let id = third.id;
    let mut harness = shown(model);
    harness.set_size(MIN_SIZE);
    Section::Instrument.set_open(&harness.ctx, id, true);
    harness.run();
    open(&mut harness, "Track 3 MIDI export note");
    let before = harness.get_by_label("Track 3 handle").rect();
    for _ in 0..40 {
        press(&mut harness, Key::Tab);
        assert!(egui::Popup::is_any_open(&harness.ctx));
        assert_eq!(harness.get_by_label("Track 3 handle").rect(), before);
    }
    Ok(())
}

#[test]
fn a_question_that_is_cancelled_gives_the_keyboard_back() -> TestResult {
    for (control, by_menu) in [("Open…", false), ("Track 2 handle", true)] {
        for by_escape in [false, true] {
            let (mut harness, menu, _output, _host) = with_menu();
            harness.state_mut().model.cycle_step(0, 0);
            harness.run();
            harness.get_by_label(control).focus();
            harness.run();
            if by_menu {
                menu.send(MenuAction::Open)?;
                harness.run();
            } else {
                press(&mut harness, Key::Space);
            }
            harness.get_by_label("Cancel").focus();
            harness.run();
            let key = if by_escape { Key::Escape } else { Key::Enter };
            press(&mut harness, key);
            assert!(harness.query_by_label("Cancel").is_none());
            assert_eq!(focused_name(&harness).as_deref(), Some(control));
        }
    }
    Ok(())
}

#[test]
fn a_request_from_the_menu_leaves_the_keyboard_on_an_open_question() -> TestResult {
    for second in [MenuAction::Quit, MenuAction::Save, MenuAction::OpenWebsite] {
        let (mut harness, menu, _output, _host) = with_menu();
        harness.state_mut().model.cycle_step(0, 0);
        harness.run();
        harness.get_by_label("Track 2 handle").focus();
        harness.run();
        menu.send(MenuAction::Open)?;
        harness.run();
        // Before the keyboard is on the question, and after.
        menu.send(second)?;
        harness.run();
        harness.get_by_label("Cancel").focus();
        harness.run();
        menu.send(second)?;
        harness.run();
        assert_eq!(focused_name(&harness).as_deref(), Some("Cancel"));
        press(&mut harness, Key::Enter);
        assert!(harness.query_by_label("Cancel").is_none());
        assert_eq!(focused_name(&harness).as_deref(), Some("Track 2 handle"));
    }
    Ok(())
}

#[test]
fn a_request_from_the_menu_leaves_the_keyboard_on_the_offer_to_restore() -> TestResult {
    let (mut harness, menu, _output, _host) = with_menu();
    harness.state_mut().recovered = Some(four_tracks());
    harness.run();
    harness.get_by_label("Restore it").focus();
    harness.run();
    menu.send(MenuAction::Save)?;
    harness.run();
    assert_eq!(focused_name(&harness).as_deref(), Some("Restore it"));
    Ok(())
}

#[test]
fn the_arrows_follow_rows_and_columns_in_the_hi_hat_grids() {
    for size in [MIN_SIZE, OPENING_SIZE] {
        let mut harness = shown(four_tracks());
        harness.set_size(size);
        harness.run();
        for list in ["Track 2 sound", "New instrument"] {
            open(&mut harness, list);
            if list == "New instrument" {
                harness.get_by_label("Hi-hat presets").click_accesskit();
                harness.run();
            }
            harness.get_by_label("Hi-hat · Bow · Closed").focus();
            harness.run();
            for (key, destination) in [
                (Key::ArrowDown, "Hi-hat · Edge · Closed"),
                (Key::ArrowRight, "Hi-hat · Edge · Half-open"),
                (Key::ArrowUp, "Hi-hat · Bow · Half-open"),
                (Key::ArrowLeft, "Hi-hat · Bow · Closed"),
                (Key::ArrowDown, "Hi-hat · Edge · Closed"),
                (Key::ArrowDown, "Hi-hat · Bell · Closed"),
                (Key::ArrowDown, "Hi-hat · Pedal · Chick"),
                (Key::ArrowRight, "Hi-hat · Foot splash"),
            ] {
                press(&mut harness, key);
                assert_eq!(
                    focused_name(&harness).as_deref(),
                    Some(destination),
                    "{list}, {size:?}"
                );
                assert!(in_sight(&harness, destination));
            }
            press(&mut harness, Key::Escape);
            assert!(!egui::Popup::is_any_open(&harness.ctx));
        }
    }
}

#[test]
fn the_next_column_of_ride_sounds_can_be_chosen_with_right_and_enter() -> TestResult {
    let mut harness = shown(four_tracks());
    open(&mut harness, "Track 1 sound");
    go_to(&mut harness, Key::ArrowDown, "Ride · Bow · Bright")?;
    press(&mut harness, Key::ArrowRight);
    assert_eq!(focused_name(&harness).as_deref(), Some("Ride · Bow · Dark"));
    press(&mut harness, Key::Enter);
    assert!(!egui::Popup::is_any_open(&harness.ctx));
    assert_eq!(focused_name(&harness).as_deref(), Some("Track 1 sound"));
    assert_eq!(row(&harness, 0)?.sound.variant, 1);
    Ok(())
}

#[test]
fn the_swing_amount_stays_beside_its_menu_as_the_card_wraps() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = four_tracks();
    model.swing = Swing::Sixteenth(SwingAmount::DEFAULT);
    model.rows.first_mut().ok_or("track")?.swing = Some(Swing::Eighth(SwingAmount::DEFAULT));
    let mut harness = shown(model);
    for size in [
        MIN_SIZE,
        OPENING_SIZE,
        egui::vec2(1_120.0, OPENING_SIZE.y),
        egui::vec2(1_150.0, OPENING_SIZE.y),
    ] {
        harness.set_size(size);
        harness.run();
        for name in ["Pattern swing", "Track 1 swing"] {
            let menu = harness.get_by_label(name).rect();
            let number = harness.get_by_label(&format!("{name} percentage")).rect();
            assert!(
                menu.y_range().contains(number.center().y),
                "{size:?} {menu:?} {number:?}"
            );
            assert!(harness.ctx.content_rect().contains_rect(number), "{name}");
        }
    }
    Ok(())
}

#[test]
fn queued_tempo_and_length_edits_survive_neighbouring_row_controls() -> TestResult {
    use super::test_support::delayed_click;
    for size in [MIN_SIZE, OPENING_SIZE] {
        let mut h = shown(four_tracks());
        h.set_size(size);
        h.run();
        let len = row(&h, 0)?.cell.len().get();
        let longer = delayed_click(h.get_by_label("Track 1 longer cell"));
        h.get_by_label("Track 1 own tempo").click();
        h.run();
        h.event(longer);
        h.run();
        assert_eq!(row(&h, 0)?.cell.len().get(), len + 1);

        let tempo = delayed_value(h.get_by_label("Track 1 own tempo BPM"), 137.0);
        let shorter = delayed_click(h.get_by_label("Track 1 shorter cell"));
        for item in ["Track 1 step duration", "Tuplet"] {
            h.get_by_label(item).click();
            h.run();
        }
        h.event(tempo);
        h.run();
        h.event(shorter);
        h.run();
        let track = row(&h, 0)?;
        assert_eq!(track.own_bpm.map(syzygy_engine::Tempo::bpm), Some(137));
        assert_eq!(track.step, StepChoice::DEFAULT_TUPLET);
        assert_eq!(track.cell.len().get(), len);
    }
    Ok(())
}

#[test]
fn pasting_a_long_number_keeps_the_targets_after_its_label() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount, Tempo};
    for field in [
        "Track 1 tuplet steps",
        "Track 1 tuplet beats",
        "Track 1 swing percentage",
    ] {
        let mut model = four_tracks();
        let track = model.rows.first_mut().ok_or("row")?;
        track.step = StepChoice::DEFAULT_TUPLET;
        track.swing = Some(Swing::Sixteenth(SwingAmount::DEFAULT));
        track.own_bpm = Some(Tempo::new(120)?);
        let mut h = window(quiet_for(model), 928.0, egui::Theme::Dark);
        h.run();
        let bpm = "Track 1 own tempo BPM";
        let targets = |h: &Shown| {
            [bpm, "Track 1 shorter cell", "Track 1 tuplet beats"]
                .map(|name| h.get_by_label(name).accesskit_node().locate())
        };
        let before = targets(&h);
        let adjustment = delayed_value(h.get_by_label(bpm), 137.0);
        h.get_by_label(field).click();
        h.run();
        h.event(egui::Event::Paste(format!("{}12", "0".repeat(90))));
        h.run();
        assert_eq!(focused_name(&h).as_deref(), Some(field));
        assert_eq!(targets(&h), before, "{field}");
        h.event(adjustment);
        h.run();
        assert_eq!(row(&h, 0)?.own_bpm, Some(Tempo::new(137)?));
    }
    Ok(())
}

#[test]
fn a_delayed_swing_edit_still_reaches_the_percentage_after_inserting_a_tuplet() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    for target in [0, 1] {
        let mut model = four_tracks();
        let other = Some(Swing::Sixteenth(SwingAmount::DEFAULT));
        model.rows.get_mut(1).ok_or("second track")?.swing = other;
        let mut h = shown(model);
        for item in ["Track 1 swing", "1/16 swing"] {
            h.get_by_label(item).click();
            h.run();
        }
        let adjustment = delayed_value(h.get_by_label("Track 1 swing percentage"), 71.0);
        for item in ["Track 1 step duration", "Tuplet"] {
            h.get_by_label(item).click();
            h.run();
        }
        assert_eq!(row(&h, 0)?.step, StepChoice::DEFAULT_TUPLET);
        if target == 1 {
            h.state_mut().model.move_row(0, 1);
            h.run();
        }
        h.event(adjustment);
        h.run();
        assert_eq!(row(&h, target)?.step, StepChoice::DEFAULT_TUPLET);
        assert_eq!(
            row(&h, target)?.swing,
            Some(Swing::Sixteenth(SwingAmount::new(71).ok_or("amount")?))
        );
        assert_eq!(row(&h, 1 - target)?.swing, other);
    }
    Ok(())
}

#[test]
fn replacing_a_pattern_retires_its_swing_adjustment() -> TestResult {
    use super::test_support::with_sound_for;
    use syzygy_document::storage;
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = four_tracks();
    model.swing = Swing::Sixteenth(SwingAmount::DEFAULT);
    let (app, _, host) = with_sound_for(model.clone());
    let mut h = window(app, 1000.0, egui::Theme::Dark);
    h.run();
    let label = "Pattern swing percentage";
    let adjustment = delayed_value(h.get_by_label(label), 71.0);
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("another.json");
    model.swing = Swing::Sixteenth(SwingAmount::new(65).ok_or("65")?);
    storage::save(&path, &model)?;
    host.borrow_mut().answers = [path].into();
    h.get_by_label("Open…").click();
    h.run();
    assert_eq!(h.state().model.swing, model.swing);
    h.event(adjustment);
    h.run();
    assert_eq!(h.state().model.swing, model.swing);
    assert!(!h.state().is_edited());
    h.get_by_label(label).set_value_accesskit(71.0);
    h.run();
    assert_eq!(
        h.state().model.swing,
        Swing::Sixteenth(SwingAmount::new(71).ok_or("71")?)
    );
    assert!(h.state().is_edited());
    Ok(())
}

#[test]
fn replacing_or_reopening_a_pattern_retires_its_tempo_and_master_adjustments() -> TestResult {
    use super::test_support::with_sound_for;
    use syzygy_document::storage;
    use syzygy_engine::Tempo;

    let mut model = four_tracks();
    let (app, _, host) = with_sound_for(model.clone());
    let mut h = window(app, 1000.0, egui::Theme::Dark);
    h.run();
    let tempo = "Tempo in beats per minute";
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("another.json");
    model.bpm = Tempo::new(165)?;
    storage::save(&path, &model)?;
    host.borrow_mut().answers = [path.clone(), path].into();
    for _ in 0..2 {
        let adjustments = [tempo, "Master volume", "Master equalizer mid"]
            .map(|name| delayed_value(h.get_by_label(name), 71.0));
        let switch = h.get_by_label("Metronome").accesskit_node().locate();
        h.get_by_label("Open…").click();
        h.run();
        assert_eq!(h.state().model.bpm, model.bpm);
        for adjustment in adjustments {
            h.event(adjustment);
        }
        h.run();
        assert_eq!(h.state().model.bpm, model.bpm);
        assert_eq!(h.state().model.master, model.master);
        assert!(!h.state().is_edited());
        assert_eq!(
            h.get_by_label("Metronome").accesskit_node().locate(),
            switch
        );
    }
    let fresh = h.get_by_label(tempo).accesskit_node().locate();
    h.get_by_label(tempo).set_value_accesskit(71.0);
    h.run();
    assert!(h.state().is_edited());
    for (action, expected) in [("Undo", 165), ("Redo", 71)] {
        h.get_by_label(action).click();
        h.run();
        assert_eq!(h.state().model.bpm, Tempo::new(expected)?);
        assert_eq!(h.get_by_label(tempo).accesskit_node().locate(), fresh);
    }
    Ok(())
}

#[test]
fn a_master_adjustment_survives_the_layout_breakpoint() {
    let wide = egui::vec2(1000., 640.);
    for (from, to) in [(wide, MIN_SIZE), (MIN_SIZE, wide)] {
        let mut h = window(quiet_for(four_tracks()), from.x, egui::Theme::Dark);
        h.run();
        let mid = "Master equalizer mid";
        h.get_by_label(mid).set_value_accesskit(12.0);
        h.run();
        assert_eq!(h.state().model.master.eq.mid, 12);
        // The slider and its numeric editor are separate accessibility targets.
        h.get_by_role_and_label(egui::Role::Slider, mid).focus();
        h.run();
        let adjustment = delayed_value(h.get_by_label(mid), -3.0);
        let controls = [
            "Master volume",
            "Master equalizer low",
            mid,
            "Master equalizer high",
            "Reset master equalizer",
        ];
        let before = controls.map(|name| h.get_by_label(name).accesskit_node().locate());
        h.set_size(to);
        h.run();
        assert_eq!(
            before,
            controls.map(|name| h.get_by_label(name).accesskit_node().locate())
        );
        assert_eq!(focused_name(&h).as_deref(), Some(mid));
        press(&mut h, Key::ArrowLeft);
        assert_eq!(h.state().model.master.eq.mid, 11);
        h.event(adjustment);
        h.run();
        assert_eq!(h.state().model.master.eq.mid, -3, "resize from {from:?}");
    }
}

#[test]
fn cancelling_quit_does_not_enable_actions_from_the_disabled_editor() -> TestResult {
    use super::test_support::delayed_click;
    use syzygy_engine::{Swing, SwingAmount};
    let (mut h, menu, _, _) = with_menu();
    h.state_mut().model.swing = Swing::Sixteenth(SwingAmount::DEFAULT);
    h.state_mut()
        .model
        .rows
        .first_mut()
        .ok_or("no track")?
        .swing = Some(Swing::Eighth(SwingAmount::DEFAULT));
    h.run();
    menu.send(MenuAction::Quit)?;
    h.run();
    h.get_by_label("Unsaved changes");
    let values = [
        "Tempo in beats per minute",
        "Master volume",
        "Master equalizer mid",
        "Pattern swing percentage",
        "Track 1 swing percentage",
        "Track 1 volume",
    ]
    .map(|label| {
        let field = h.get_by_label(label);
        assert!(field.accesskit_node().is_disabled(), "{label}");
        (label, delayed_value(field, 71.0))
    });
    let clicks = ["Track 1 mute", "Remove track 2"].map(|label| {
        let button = h.get_by_label(label);
        assert!(button.accesskit_node().is_disabled(), "{label}");
        (label, delayed_click(button))
    });
    h.get_by_label("Cancel").click();
    h.run();
    let before = h.state().model.clone();
    for (label, event) in values.into_iter().chain(clicks) {
        h.event(event);
        h.run();
        assert!(h.state().model == before, "{label}");
    }
    h.get_by_label("Track 1 mute").click_accesskit();
    h.run();
    assert!(row(&h, 0)?.muted);
    Ok(())
}

#[test]
fn the_grid_hint_keeps_queued_length_clicks_on_their_buttons() -> TestResult {
    use super::test_support::delayed_click;
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = four_tracks();
    model.rows.first_mut().ok_or("track")?.step = StepChoice::Quarter;
    let mut h = shown(model);
    h.set_size(MIN_SIZE);
    h.run();
    let len = row(&h, 0)?.cell.len().get();
    let longer = delayed_click(h.get_by_label("Track 1 longer cell"));
    h.state_mut().model.swing = Swing::Sixteenth(SwingAmount::DEFAULT);
    h.run();
    h.event(longer);
    h.run();
    assert_eq!(row(&h, 0)?.cell.len().get(), len + 1);
    let shorter = delayed_click(h.get_by_label("Track 1 shorter cell"));
    h.state_mut().model.swing = Swing::Straight;
    h.run();
    h.event(shorter);
    h.run();
    assert_eq!(row(&h, 0)?.cell.len().get(), len);
    Ok(())
}
