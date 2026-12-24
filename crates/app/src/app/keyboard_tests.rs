//! The window used without a mouse: where the keyboard is, whether that can be
//! seen, and where it goes when what it was on is gone.

use std::error::Error;

use eframe::egui::{self, Key};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use syzygy::model::{Model, StepChoice};

use super::test_support::quiet_for;
use super::ui_tests::{row, window};
use super::{DrumApp, Section};
use crate::fixtures::four_tracks;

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

const LISTS: [(&str, &str); 6] = [
    ("Track 1 instrument", "Cowbell"),
    ("Track 1 instrument", "Make an instrument…"),
    ("Track 1 sound", "Dark"),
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
fn the_lists_of_an_instrument_close_too() -> TestResult {
    let mut model = four_tracks();
    model.make_instrument(0, &|_| false);
    let id = model.rows.first().ok_or("no track")?.id;
    let mut harness = shown(model);
    Section::Instrument.set_open(&harness.ctx, id, true);
    harness.run();
    for (list, item) in [
        ("Track 1 start from", "Tom"),
        ("Track 1 MIDI note", "56 Cowbell"),
    ] {
        open(&mut harness, list);
        harness.get_by_label(item).click_accesskit();
        harness.run();
        assert!(!egui::Popup::is_any_open(&harness.ctx), "{item}");
        assert_eq!(focused_name(&harness).as_deref(), Some(list));
    }
    let made = row(&harness, 0)?.instrument.made().ok_or("not made")?;
    assert_eq!(made.key.number(), 56);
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
