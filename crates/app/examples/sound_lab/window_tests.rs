//! Test the actual lab controls with a private kit and a recording output.

use super::*;
use crate::fake::{Heard, Queue};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

type TestResult = Result<(), Box<dyn Error>>;
type Window = Harness<'static, Bench>;

struct Bench {
    lab: Session,
    audio: Queue,
    status: Option<Transport>,
    _folder: tempfile::TempDir,
}

fn shown() -> Result<Window, Box<dyn Error>> {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("kit.json");
    std::fs::copy(KIT_FILE, &file)?;
    let lab = Session::open(
        Audition::new()?,
        8_000,
        file,
        folder.path().join("instruments.json"),
    );
    let state = Bench {
        lab,
        audio: Queue::default(),
        status: Some(Transport::Stopped),
        _folder: folder,
    };
    Ok(Harness::builder().with_size([900.0, 520.0]).build_ui_state(
        |ui, state: &mut Bench| state.lab.show(ui, &mut state.audio, state.status),
        state,
    ))
}

fn click(window: &mut Window, label: &str) {
    window.get_by_label(label).click();
    window.run();
}

fn resume(window: &mut Window, draft: &str) {
    window.get_by_label_contains(draft).click();
    window.run();
}

fn close_requested(window: &mut Window) {
    window
        .input_mut()
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    window.step();
}

fn sent(window: &Window, command: &egui::ViewportCommand) -> bool {
    window
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .is_some_and(|output| output.commands.contains(command))
}

#[test]
fn closing_during_a_slider_drag_keeps_the_change_and_asks() -> TestResult {
    let mut window = shown()?;
    let before = window.state().lab.work.selected().design;
    let from = window.get_by_label("Lab stick").rect().left_center() + egui::vec2(12., 0.);
    window.drag_at(from);
    window.run();
    let to = from + egui::vec2(36., 0.);
    window.hover_at(to);
    window.run();
    close_requested(&mut window);
    assert!(sent(&window, &egui::ViewportCommand::CancelClose));
    window.drop_at(to);
    window.run();
    click(&mut window, "Keep editing");
    assert_ne!(before, window.state().lab.work.selected().design);
    Ok(())
}

#[test]
fn closing_warns_about_the_last_typed_value_and_parked_drafts() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab stick");
    window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    window.event(egui::Event::Text("40".to_owned()));
    window.run();
    close_requested(&mut window);
    assert!(sent(&window, &egui::ViewportCommand::CancelClose));
    window.run();
    click(&mut window, "Keep editing");
    for label in ["Open", "Kick (the kit)"] {
        click(&mut window, label);
    }
    assert_eq!(window.state().lab.drafts.len(), 1);
    close_requested(&mut window);
    assert!(sent(&window, &egui::ViewportCommand::CancelClose));
    window.run();
    window.get_by_label("Discard and close").click_accesskit();
    window.step();
    assert!(sent(&window, &egui::ViewportCommand::Close));
    close_requested(&mut window);
    assert!(!sent(&window, &egui::ViewportCommand::CancelClose));
    Ok(())
}

#[test]
fn a_fresh_or_saved_lab_can_close_and_later_edits_clear_the_success_message() -> TestResult {
    let mut window = shown()?;
    close_requested(&mut window);
    assert!(!sent(&window, &egui::ViewportCommand::CancelClose));
    click(&mut window, "Lab save to the app");
    close_requested(&mut window);
    assert!(!sent(&window, &egui::ViewportCommand::CancelClose));
    let message = "My Ride is saved in the app. Rebuild Syzygy to use these changes.";
    window.get_by_label(message);
    click(&mut window, "Lab duplicate sound");
    assert!(window.query_by_label(message).is_none());
    Ok(())
}

#[test]
fn choosing_a_comparison_without_a_mouse_closes_the_menu() -> TestResult {
    for enter in [true, false] {
        let mut window = shown()?;
        click(&mut window, "Compare with");
        if enter {
            window.get_by_label("Tom").focus();
            window.run();
            window.key_press(egui::Key::Enter);
        } else {
            window.get_by_label("Tom").click_accesskit();
        }
        window.run();
        assert_eq!(window.state().lab.comparison.instrument(), Instrument::Tom);
        assert!(!egui::Popup::is_any_open(&window.ctx));
    }
    Ok(())
}

#[test]
fn the_lab_stops_offering_play_and_listen_after_device_loss() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Play");
    assert_eq!(window.state().audio.calls.last(), Some(&Heard::Play));
    window.state_mut().status = None;
    window.state_mut().audio.calls.clear();
    window.key_press(egui::Key::Space);
    window.run();
    click(&mut window, "Play");
    click(&mut window, "Lab listen");
    assert_eq!(window.state().audio.calls, []);
    window.get_by_label("Audio output lost. Reopen Sound Lab to reconnect.");
    Ok(())
}

#[test]
fn saving_by_screen_reader_keeps_the_number_still_being_typed() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab stick");
    window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    window.event(egui::Event::Text("40".to_owned()));
    window.run();
    window.get_by_label("Lab save to the app").click_accesskit();
    window.run();
    let lab = &window.state().lab;
    let kept = lab.shelf.own().first().ok_or("lost the save")?;
    let mut design = kept.sounds.get(0).design;
    let stick = design
        .knobs()
        .into_iter()
        .find(|k| k.id == "stick")
        .ok_or("no stick")?;
    assert!((*stick.value - 0.4).abs() < 1e-6);
    window.get_by_label("My Ride is saved in the app. Rebuild Syzygy to use these changes.");
    Ok(())
}

#[test]
fn returning_to_a_draft_reopens_the_sound_that_was_being_edited() -> TestResult {
    let mut window = shown()?;
    for label in ["Open", "Snare (the kit)", "Lab duplicate sound"] {
        click(&mut window, label);
    }
    let chosen = window.state().lab.work.chosen;
    assert_ne!(chosen, 0);
    for label in ["Open", "Hi-hat (the kit)", "Open"] {
        click(&mut window, label);
    }
    resume(&mut window, "Draft 1 · Snare");
    assert_eq!(window.state().lab.work.chosen, chosen);
    assert_eq!(
        window.state().lab.comparison.instrument(),
        Instrument::Snare
    );
    Ok(())
}

#[test]
fn two_unsaved_instruments_can_both_be_resumed() -> TestResult {
    let mut window = shown()?;
    for label in [
        "Open",
        "Ride (the kit)",
        "Lab duplicate sound",
        "Open",
        "Kick (the kit)",
        "Lab duplicate sound",
        "Open",
        "Snare (the kit)",
        "Open",
    ] {
        click(&mut window, label);
    }
    assert!(
        window.query_by_label_contains("Draft 1 · Ride").is_some(),
        "lost the first draft"
    );
    resume(&mut window, "Draft 1 · Ride");
    assert_eq!(window.state().lab.work.target(), Some(Instrument::Ride));
    click(&mut window, "Open");
    resume(&mut window, "Draft 1 · Kick");
    assert_eq!(window.state().lab.work.target(), Some(Instrument::Kick));
    Ok(())
}
#[test]
fn a_new_technique_returns_to_the_edit_even_on_the_same_instrument() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Comparison sound");
    click(&mut window, "Ride · Bell · Ping");
    window.state_mut().audio.calls.clear();
    click(&mut window, "Lab playing technique");
    click(&mut window, "Ride · Edge");
    let state = window.state();
    assert_eq!(
        state.lab.work.selected().articulation,
        Some(Articulation::RideEdge)
    );
    assert_eq!(state.lab.heard(), state.lab.work.selected());
    assert_eq!(
        state.audio.calls,
        [Heard::Accepted, Heard::Listen(Some(Articulation::RideEdge))]
    );
    Ok(())
}

#[test]
fn a_new_export_note_does_not_play_or_end_a_comparison() -> TestResult {
    for compare in [false, true] {
        let mut window = shown()?;
        if compare {
            click(&mut window, "Comparison sound");
            click(&mut window, "Ride · Bell · Ping");
            assert!(matches!(window.state().lab.comparison, Comparison::Kit(_)));
        }
        let other = window.state().lab.comparison;
        window.state_mut().audio.calls.clear();
        click(&mut window, "Lab MIDI export note");
        click(&mut window, "36 Bass Drum 1");
        let state = window.state();
        assert_eq!(state.lab.work.made.sounds.get(0).key.number(), 36);
        assert_eq!(state.lab.comparison, other);
        if compare {
            assert_eq!(state.audio.calls, []);
        } else {
            assert_eq!(state.audio.calls, [Heard::Accepted]);
            let heard = state
                .audio
                .mixed
                .pattern()
                .tracks
                .first()
                .ok_or("no track")?;
            assert_eq!(heard.part.key().number(), 36);
        }
        window.state_mut().audio.calls.clear();
        click(&mut window, "Lab stick");
        window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        window.event(egui::Event::Text("40".to_owned()));
        window.key_press(egui::Key::Enter);
        window.run();
        assert_eq!(
            window.state().lab.comparison,
            Comparison::Own(Instrument::Ride)
        );
        assert_eq!(
            window.state().audio.calls,
            [Heard::Accepted, Heard::Listen(Some(Articulation::RideBow))]
        );
    }
    Ok(())
}
