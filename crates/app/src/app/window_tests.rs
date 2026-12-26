//! Tests of what the window shows and of what a click in it does.

use std::error::Error;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use syzygy_audio::StripSettings;

use super::DrumApp;
use super::test_support::{
    calls, harness, harness_for, quiet, starter_at, tempo, with_menu, with_sound,
};
use crate::fake::{self, Call, FakeHost};
use crate::host::FileRequest;
use crate::menu::{Export, MenuAction, WEBSITE};
use syzygy::theme;
use syzygy_document::fixtures::{row, row_mut};
use syzygy_document::model::Model;

#[test]
fn a_first_launch_shows_the_starter_groove_with_nothing_to_save() {
    let first_launch = DrumApp::new(Box::new(FakeHost(fake::host([]))));
    assert_eq!(first_launch.model, Model::default());
    assert!(!first_launch.is_edited());
}

fn assert_starter_fits(beat: Option<f64>) {
    let mut harness = harness_for(starter_at(beat));
    harness.run();
    // Less than the window: what is cut off is said to end at its edge.
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, crate::OPENING_SIZE).shrink(1.0);
    for label in [
        "Track 1 step 1: accent",
        "Track 2 step 1: accent",
        "Track 3 step 5: accent",
        "Track 4 step 3: rest",
        "Add track",
    ] {
        let rect = harness.get_by_label(label).rect();
        assert!(
            window.contains_rect(rect),
            "{label} at {rect:?} outside {window:?}"
        );
    }
    harness.get_by_label("Realigns every 42 beats (10½ bars of 4/4)");
}

#[test]
fn the_opening_window_shows_all_starter_rows_and_add_track_without_scrolling() {
    assert_starter_fits(None);
    assert_starter_fits(Some(1.3));
}

#[test]
fn add_track_is_reachable_with_the_no_sound_notice() {
    let app = DrumApp::new(Box::new(FakeHost(fake::host([]))));
    let mut harness = harness_for(app);
    harness.run();
    harness.get_by_label_contains("No sound");
    let before = harness.state().model.rows.len();
    harness.get_by_label("Add track").scroll_to_me();
    harness.run();
    harness.get_by_label("Add track").click();
    harness.run();
    assert_eq!(harness.state().model.rows.len(), before + 1);
}

#[test]
fn clicking_a_step_changes_the_model() -> Result<(), Box<dyn Error>> {
    let mut harness = harness();
    harness.get_by_label("Track 2 step 3: rest").click();
    harness.run();
    let hi_hat = harness.state().model.rows.get(1).ok_or("no hi-hat row")?;
    assert_eq!(hi_hat.notation, "X.x.");
    harness.get_by_label("Track 2 step 3: stroke");
    Ok(())
}

#[test]
fn right_clicking_a_step_clears_it() -> Result<(), Box<dyn Error>> {
    let mut harness = harness();
    harness
        .get_by_label("Track 2 step 1: accent")
        .click_secondary();
    harness.run();
    let hi_hat = harness.state().model.rows.get(1).ok_or("no hi-hat row")?;
    assert_eq!(hi_hat.notation, "....");
    Ok(())
}

#[test]
fn own_tempo_starts_from_the_master_tempo() -> Result<(), Box<dyn Error>> {
    let mut harness = harness();
    harness.get_by_label("Track 1 own tempo").click();
    harness.run();
    let ride = harness.state().model.rows.first().ok_or("no ride row")?;
    assert_eq!(ride.own_bpm, Some(tempo(100)));
    harness.get_by_label("Track 1 own tempo BPM");
    Ok(())
}

#[test]
fn the_master_controls_exist() {
    let harness = harness();
    harness.get_by_label("Master volume");
    harness.get_by_label("Master equalizer low");
    harness.get_by_label("Master equalizer mid");
    harness.get_by_label("Master equalizer high");
    harness.get_by_label("Reset master equalizer");
}

#[test]
fn the_reset_button_makes_the_master_equalizer_flat() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.state_mut().model.master.set_eq(3, 0, -3);
    harness.run();
    harness.get_by_label("Reset master equalizer").click();
    harness.run();
    assert!(harness.state().model.master.eq.is_flat());
    assert_eq!(
        calls(&output).last(),
        Some(&Call::Master(StripSettings::NEUTRAL))
    );
}

#[test]
fn add_track_adds_a_row() {
    // Tall enough that the button below the rows is on screen.
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 900.0))
        .build_ui_state(|ui, app: &mut DrumApp| app.show(ui), quiet());
    theme::install(&harness.ctx);
    harness.run();
    harness.get_by_label("Add track").click();
    harness.run();
    assert_eq!(harness.state().model.rows.len(), 5);
}

#[test]
fn menu_choices_ask_for_the_same_files_as_the_buttons() -> Result<(), Box<dyn Error>> {
    let (mut harness, menu, _output, host) = with_menu();
    for action in [
        MenuAction::SaveAs,
        MenuAction::Open,
        MenuAction::Export(Export::Midi),
        MenuAction::Export(Export::Wav),
        MenuAction::Export(Export::Overview),
    ] {
        menu.send(action)?;
    }
    harness.step();
    assert_eq!(
        host.borrow().asked,
        vec![
            FileRequest::SavePattern,
            FileRequest::OpenPattern,
            FileRequest::ExportMidi,
            FileRequest::ExportWav,
            FileRequest::ExportOverview
        ]
    );
    Ok(())
}

#[test]
fn the_help_item_opens_the_project_page_in_a_browser() -> Result<(), Box<dyn Error>> {
    let (mut harness, menu, _output, _host) = with_menu();
    menu.send(MenuAction::OpenWebsite)?;
    harness.step();
    let opened = harness.output().platform_output.commands.iter().any(
        |command| matches!(command, egui::OutputCommand::OpenUrl(open) if open.url == WEBSITE),
    );
    assert!(opened);
    Ok(())
}

#[test]
fn a_menu_without_events_leaves_the_window_alone() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    assert!(calls(&output).iter().all(|call| *call != Call::Play));
}

// ---- identity of tracks --------------------------------------------------

#[test]
fn an_open_equalizer_stays_with_its_track_when_a_row_above_is_removed() {
    let mut harness = harness();
    harness.get_by_label("Track 2 equalizer").click();
    harness.run();
    harness.get_by_label("Track 2 equalizer low");

    // The ride goes: the hi-hat is track 1 now, with its equalizer still open.
    harness.get_by_label("Remove track 1").click();
    harness.run();
    harness.run();
    harness.get_by_label("Track 1 equalizer low");
    assert!(harness.query_by_label("Track 2 equalizer low").is_none());
}

// ---- what the steps are called ----------------------------------------------

#[test]
fn steps_and_cell_buttons_are_named_by_track_number() -> Result<(), Box<dyn Error>> {
    let mut harness = harness();
    harness.run();
    // Two tracks on the same instrument still need distinct control names.
    let model = &mut harness.state_mut().model;
    model.add_row();
    row_mut(model, 4)?.instrument = row(model, 0)?.instrument.clone();
    harness.run();
    let model = &harness.state().model;
    assert_eq!(row(model, 0)?.instrument, row(model, 4)?.instrument);
    harness.get_by_label("Track 1 step 1: accent");
    harness.get_by_label("Track 5 step 1: accent");
    harness.get_by_label("Track 1 shorter cell");
    harness.get_by_label("Track 5 longer cell");
    Ok(())
}

#[test]
fn a_screen_reader_finds_what_is_seen_and_not_what_is_scrolled_behind_it() {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 420.0))
        .build_ui_state(|ui, app: &mut DrumApp| app.show(ui), quiet());
    theme::install(&harness.ctx);
    harness.run();
    harness.get_by_label("Add track").scroll_to_me();
    harness.run();
    let hidden = "Track 1 notation";
    let window = harness.ctx.content_rect();
    assert!(harness.get_by_label(hidden).rect().bottom() <= window.top());
    let covering = ["Play", "Open…", "Save", "Reset master equalizer"];
    for place in covering.map(|label| harness.get_by_label(label).rect()) {
        let under: Vec<_> = harness
            .get_all_by(|node| {
                node.label()
                    .is_some_and(|label| label.starts_with("Track "))
            })
            .filter(|node| node.rect().contains(place.center()))
            .collect();
        assert!(under.is_empty(), "{under:?}");
    }
    // It can still be reached.
    harness.get_by_label(hidden).scroll_to_me();
    harness.run();
    assert!(window.contains_rect(harness.get_by_label(hidden).rect()));
}
