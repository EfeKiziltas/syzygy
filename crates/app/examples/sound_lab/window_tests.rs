//! Test the actual lab controls with a private kit and a recording output.

#[path = "../../tests/support/reader.rs"]
mod reader;

use super::*;
use crate::fake::{Heard, Queue};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use reader::delayed_click;

type TestResult = Result<(), Box<dyn Error>>;
type Window = Harness<'static, Bench>;

struct Bench {
    lab: Session,
    job: Option<Job>,
    delay_synthesis: bool,
    synthesis: Option<Job>,
    audio: Queue,
    status: Option<Transport>,
    folder: tempfile::TempDir,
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
        job: None,
        delay_synthesis: false,
        synthesis: None,
        audio: Queue::default(),
        status: Some(Transport::Stopped),
        folder,
    };
    Ok(Harness::builder()
        .with_size([900.0, 520.0])
        .with_context_setup(theme::install)
        .build_ui_state(
            |ui, state: &mut Bench| {
                state.lab.receive_close(ui.ctx());
                let ctx = ui.ctx().clone();
                if let Some(job) = state.lab.show(ui, &mut state.audio, state.status, |work| {
                    let (job, reply) = background::for_window(&ctx, move || work.run());
                    if state.delay_synthesis {
                        assert!(state.synthesis.replace(job).is_none());
                    } else {
                        job();
                    }
                    reply
                }) {
                    assert!(state.job.replace(job).is_none());
                }
            },
            state,
        ))
}

fn complete_save(window: &mut Window) -> TestResult {
    let job = window.state_mut().job.take().ok_or("no save requested")?;
    job();
    window.step();
    Ok(())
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

fn drag_stick(window: &mut Window) -> egui::Pos2 {
    let from = window.get_by_label("Lab stick").rect().left_center() + egui::vec2(12., 0.);
    window.drag_at(from);
    window.run();
    let to = from + egui::vec2(36., 0.);
    window.hover_at(to);
    window.run();
    to
}

#[test]
fn closing_during_a_slider_drag_keeps_the_change_and_asks() -> TestResult {
    let mut window = shown()?;
    let before = window.state().lab.work.selected().design;
    let to = drag_stick(&mut window);
    close_requested(&mut window);
    assert!(sent(&window, &egui::ViewportCommand::CancelClose));
    window.drop_at(to);
    window.run();
    click(&mut window, "Keep editing");
    assert_ne!(before, window.state().lab.work.selected().design);
    Ok(())
}

#[test]
fn copying_a_typed_kit_edit_cannot_press_the_save_button_that_appears() -> TestResult {
    let mut window = shown()?;
    for label in ["Open", "Ride (the kit)", "Lab stick"] {
        click(&mut window, label);
    }
    window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    window.event(egui::Event::Text("40".into()));
    window.run();
    assert!(window.query_by_label("Save Ride to the kit").is_none());
    window.get_by_label("Copy code").click_accesskit();
    // The edit commits first. The click must still reach Copy code
    // when the new Save button has appeared beside it.
    window.step();
    assert!(window.state().job.is_none());
    assert_eq!(copied_text(&window), [] as [&str; 0]);
    let mut design = window.state().lab.work.selected().design;
    let stick = syzygy_document::fixtures::knob(&mut design, "stick")?;
    assert!((*stick - 0.4).abs() < 1e-6);
    let expected = super::code(design);
    window.step();
    assert!(window.state().job.is_none());
    assert_eq!(copied_text(&window), [expected]);
    Ok(())
}

#[test]
fn a_kit_save_waits_for_the_held_knob_too() -> TestResult {
    let mut window = shown()?;
    for label in ["Open", "Ride (the kit)", "Lab duplicate sound"] {
        click(&mut window, label);
    }
    let before = window.state().lab.work.selected().design;
    let to = drag_stick(&mut window);
    let button = "Save Ride to the kit";
    let press = delayed_click(window.get_by_label(button));
    window.get_by_label(button).click_accesskit();
    window.run();
    assert!(window.state().job.is_none());
    window.drop_at(to);
    window.run();
    let after = window.state().lab.work.selected().design;
    assert_ne!(before, after);
    window.event(press);
    window.run();
    assert!(window.state().job.is_none());
    click(&mut window, button);
    complete_save(&mut window)?;
    let lab = &window.state().lab;
    assert!(lab.files.is_saved(&lab.work), "{:?}", lab.said);
    assert_eq!(lab.work.selected().design, after);
    Ok(())
}

#[test]
fn an_assisted_save_cannot_take_the_value_before_a_drag() -> TestResult {
    let mut window = shown()?;
    let before = window.state().lab.work.selected().design;
    let to = drag_stick(&mut window);
    window.get_by_label("Lab save to the app").click_accesskit();
    window.run();
    assert!(window.state().job.is_none());
    window.drop_at(to);
    window.run();
    let after = window.state().lab.work.selected().design;
    assert_ne!(before, after);
    click(&mut window, "Lab save to the app");
    complete_save(&mut window)?;
    let kept = window
        .state()
        .lab
        .files
        .shelf
        .own()
        .first()
        .ok_or("lost save")?;
    assert_eq!(kept.sounds.get(0).design, after);
    Ok(())
}

fn quit_while_hidden(window: &mut Window, minimised: bool) -> TestResult {
    use egui::ViewportCommand::{CancelClose, Close, Focus, Minimized};

    let mut input = egui::RawInput::default();
    let root = egui::ViewportId::ROOT;
    let viewport = input.viewports.entry(root).or_default();
    viewport.minimized = Some(minimised);
    viewport.occluded = Some(!minimised);
    viewport.events.push(egui::ViewportEvent::Close);
    let output = window.ctx.clone().run_logic(&input, |ctx| {
        window.state_mut().lab.receive_close(ctx);
    });
    let commands = output
        .viewport_commands
        .get(&root)
        .ok_or("Quit went through without a UI pass")?;
    assert!(commands.contains(&CancelClose));
    assert!(!commands.contains(&Close));
    assert!(commands.contains(&Focus));
    assert!(commands.contains(&Minimized(false)));
    Ok(())
}

#[test]
fn quitting_a_minimised_lab_brings_the_draft_back_for_confirmation() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab duplicate sound");
    quit_while_hidden(&mut window, true)?;
    window.run();
    window.get_by_label("Discard unsaved sounds?");
    click(&mut window, "Keep editing");
    assert_eq!(window.state().lab.work.made.sounds.count(), 2);
    Ok(())
}

#[test]
fn quitting_an_occluded_lab_waits_for_the_write() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab save to the app");
    quit_while_hidden(&mut window, false)?;
    window.step();
    assert!(!sent(&window, &egui::ViewportCommand::Close));
    complete_save(&mut window)?;
    assert!(sent(&window, &egui::ViewportCommand::Close));
    close_requested(&mut window);
    assert!(!sent(&window, &egui::ViewportCommand::CancelClose));
    Ok(())
}

#[test]
fn the_lab_saves_the_final_digit_even_when_save_arrives_with_it() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab stick");
    window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    window.event(egui::Event::Text("4".into()));
    window.run();
    window
        .input_mut()
        .events
        .push(egui::Event::Text("0".into()));
    window.get_by_label("Lab save to the app").click_accesskit();
    // First deliver the final digit, then commit the number. The job
    // must not take a snapshot of the draft before both have landed.
    window.step();
    assert!(window.state().job.is_none());
    window.step();
    assert!(window.state().job.is_none());
    let mut heard = window.state().lab.heard().design;
    let knob = syzygy_document::fixtures::knob(&mut heard, "stick")?;
    assert!((*knob - 0.4).abs() < 1e-6, "stick {knob}");
    window.run();
    complete_save(&mut window)?;
    let saved = window
        .state()
        .lab
        .files
        .shelf
        .own()
        .first()
        .ok_or("missing saved instrument")?;
    let mut design = saved.sounds.get(0).design;
    let stick = syzygy_document::fixtures::knob(&mut design, "stick")?;
    assert!((*stick - 0.4).abs() < 1e-6, "stick {stick}");
    Ok(())
}

#[test]
fn a_window_command_cannot_hide_the_save_failure_that_arrives_with_it() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab save to the app");
    drop(window.state_mut().job.take().ok_or("no save")?);
    window.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    window.step();
    assert!(!sent(&window, &egui::ViewportCommand::Close));
    window.run();
    window.get_by_label_contains("Saving stopped");
    close_requested(&mut window);
    assert!(sent(&window, &egui::ViewportCommand::Close));
    Ok(())
}

#[test]
fn hidden_again_while_quit_waits_for_a_save() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab save to the app");
    close_requested(&mut window);
    window.run();
    drop(window.state_mut().job.take().ok_or("no save")?);
    let mut input = egui::RawInput::default();
    let root = egui::ViewportId::ROOT;
    input.viewports.entry(root).or_default().minimized = Some(true);
    let output = window.ctx.clone().run_logic(&input, |ctx| {
        window.state_mut().lab.receive_close(ctx);
    });
    let commands = output
        .viewport_commands
        .get(&root)
        .ok_or("the result stayed hidden")?;
    assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
    assert!(commands.contains(&egui::ViewportCommand::Focus));
    window.step();
    assert!(!sent(&window, &egui::ViewportCommand::Close));
    window.run();
    window.get_by_label_contains("Saving stopped");
    Ok(())
}

#[test]
fn covered_controls_cannot_save_a_draft_behind_discard() -> TestResult {
    for close_again in [false, true] {
        let mut window = shown()?;
        click(&mut window, "Lab duplicate sound");
        close_requested(&mut window);
        window.run();
        window.get_by_label("Discard unsaved sounds?");
        window.get_by_label("Lab save to the app").click_accesskit();
        if close_again {
            close_requested(&mut window);
            assert!(sent(&window, &egui::ViewportCommand::CancelClose));
        }
        window.run();
        assert!(window.state().job.is_none());
        assert!(window.state().lab.saving.is_none());
        window.get_by_label("Discard unsaved sounds?");
    }
    Ok(())
}

#[test]
fn quitting_in_the_same_frame_as_the_last_digit_includes_it() -> TestResult {
    for digit in [
        egui::Event::Text("0".into()),
        egui::Event::Paste("0".into()),
    ] {
        let mut window = shown()?;
        click(&mut window, "Lab stick");
        window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        window.event(egui::Event::Text("4".into()));
        window.step();
        window.event(digit);
        close_requested(&mut window);
        assert!(!sent(&window, &egui::ViewportCommand::Close));
        window.run();
        window.get_by_label("Discard unsaved sounds?");
        let mut design = window.state().lab.heard().design;
        let stick = syzygy_document::fixtures::knob(&mut design, "stick")?;
        assert!((*stick - 0.4).abs() < 1e-6, "stick {stick}");
    }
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
fn a_save_keeps_stop_available_and_waits_for_the_write_before_closing() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Play");
    window.state_mut().status = Some(Transport::Playing);
    click(&mut window, "Lab save to the app");
    assert!(
        window.state().lab.files.shelf.own().is_empty(),
        "the window performed the write"
    );
    window.get_by_label("Checking and saving…");
    let before = Arc::clone(&window.state().lab.work.made);
    window
        .get_by(|node| {
            node.role() == egui::Role::Slider && node.label().as_deref() == Some("Lab stick")
        })
        .set_value_accesskit(0.9);
    window.run();
    assert_eq!(window.state().lab.work.made, before);
    for label in ["Lab instrument name", "Lab sound name"] {
        window
            .get_by_label(label)
            .set_text_value_accesskit("Renamed");
        window.run();
        assert_eq!(window.state().lab.work.made, before, "{label}");
    }
    for label in ["Lab duplicate sound", "Open", "Lab save to the app"] {
        window.get_by_label(label).click_accesskit();
        window.run();
        assert!(!egui::Popup::is_any_open(&window.ctx));
        assert_eq!(window.state().lab.work.made, before);
    }
    click(&mut window, "Stop");
    assert_eq!(window.state().audio.calls.last(), Some(&Heard::Stop));
    close_requested(&mut window);
    assert!(sent(&window, &egui::ViewportCommand::CancelClose));
    complete_save(&mut window)?;
    assert!(sent(&window, &egui::ViewportCommand::Close));
    assert_eq!(window.state().lab.files.shelf.own().len(), 1);
    Ok(())
}

#[test]
fn losing_the_worker_leaves_the_lab_open_even_if_close_arrives_with_the_error() -> TestResult {
    for close_first in [false, true] {
        let mut window = shown()?;
        click(&mut window, "Lab save to the app");
        if close_first {
            close_requested(&mut window);
        }
        drop(window.state_mut().job.take().ok_or("lost the save")?);
        if close_first {
            window.step();
        } else {
            close_requested(&mut window);
            assert!(sent(&window, &egui::ViewportCommand::CancelClose));
        }
        assert!(!sent(&window, &egui::ViewportCommand::Close));
        window.run();
        window.get_by_label_contains("Saving stopped");
        assert_eq!(window.state().lab.files.shelf.own(), []);
        click(&mut window, "Lab save to the app");
        complete_save(&mut window)?;
        assert_eq!(window.state().lab.files.shelf.own().len(), 1);
    }
    Ok(())
}

#[test]
fn a_refused_kit_save_keeps_the_edit_and_a_retry_still_asks_about_the_other_draft() -> TestResult {
    let mut window = shown()?;
    let path = window.state().folder.path().join("kit.json");
    let previous = std::fs::read(&path)?;
    for label in ["Lab duplicate sound", "Open", "Kick (the kit)", "Lab level"] {
        click(&mut window, label);
    }
    window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    window.event(egui::Event::Text("65".to_owned()));
    window.key_press(egui::Key::Enter);
    window.run();
    let edited = Arc::clone(&window.state().lab.work.made);
    click(&mut window, "Save Kick to the kit");
    std::fs::write(&path, b"{")?;
    close_requested(&mut window);
    complete_save(&mut window)?;
    assert!(!sent(&window, &egui::ViewportCommand::Close));
    assert_eq!(std::fs::read(&path)?, b"{");
    assert_eq!(window.state().lab.work.made, edited);
    assert!(window.state().lab.said.as_ref().is_some_and(Result::is_err));

    std::fs::write(&path, previous)?;
    window.run();
    click(&mut window, "Save Kick to the kit");
    close_requested(&mut window);
    complete_save(&mut window)?;
    assert!(!sent(&window, &egui::ViewportCommand::Close));
    assert_eq!(Kit::open(&path)?.sounds(Instrument::Kick), &edited.sounds);
    window.run();
    click(&mut window, "Keep editing");
    click(&mut window, "Open");
    resume(&mut window, "Draft 1 · My Ride");
    assert_eq!(window.state().lab.work.made.sounds.count(), 2);
    Ok(())
}

#[test]
fn a_press_on_save_belongs_to_the_draft_the_player_saw() -> TestResult {
    for instrument in ["Kick", "Ride"] {
        let mut window = shown()?;
        for label in [
            "Open",
            "Ride (the kit)",
            "Lab duplicate sound",
            "Open",
            &format!("{instrument} (the kit)"),
            "Lab duplicate sound",
            "Lab duplicate sound",
            "Open",
        ] {
            click(&mut window, label);
        }
        let press = delayed_click(window.get_by_label(&format!("Save {instrument} to the kit")));
        resume(&mut window, "Draft 1 · Ride");
        window.get_by_label("Save Ride to the kit");
        window.event(press);
        window.run();
        assert!(
            window.state().job.is_none(),
            "started a write for {instrument}"
        );
    }
    Ok(())
}

#[test]
fn an_open_list_cannot_lose_a_parked_draft_during_a_save() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab duplicate sound");
    let ride = Arc::clone(&window.state().lab.work.made);
    for label in ["New instrument", "Kick · Deep", "Open"] {
        click(&mut window, label);
    }
    let press = delayed_click(window.get_by_label_contains("Draft 1 · My Ride"));
    window.get_by_label("Lab save to the app").click_accesskit();
    window.run();
    assert!(window.state().job.is_some());
    window.event(press);
    window.run();
    complete_save(&mut window)?;
    window.run();
    assert!(
        window
            .state()
            .lab
            .drafts
            .iter()
            .any(|work| work.made == ride)
    );
    Ok(())
}

#[test]
fn replacing_an_instrument_checks_the_version_the_draft_started_from() -> TestResult {
    use syzygy_document::instrument::Tint;

    for parked in [true, false] {
        let mut window = shown()?;
        let path = window.state().folder.path().join("instruments.json");
        click(&mut window, "Lab save to the app");
        complete_save(&mut window)?;
        window.run();
        let mut other = Shelf::open_app(path.clone()).0;
        let mut theirs = Arc::clone(other.own().first().ok_or("no Ride")?);
        Arc::make_mut(&mut theirs).tint = Tint::Forest;
        click(&mut window, "Lab colour brown");
        let mine = Arc::clone(&window.state().lab.work.made);
        other.keep(&theirs)?;

        if parked {
            // Saving a different instrument refreshes the whole list.
            for label in ["New instrument", "Kick · Deep", "Lab save to the app"] {
                click(&mut window, label);
            }
            complete_save(&mut window)?;
            window.run();
            click(&mut window, "Open");
            resume(&mut window, "Draft 1 · My Ride");
            // With a single pass the disabled button is still on screen
            // when the worker finishes. Try it once more before the redraw.
            window
                .ctx
                .options_mut(|options| options.max_passes = std::num::NonZeroUsize::MIN);
        }
        let before = std::fs::read(&path)?;
        for retry in [false, true] {
            let replace = "Lab replace my ride in the app";
            let press = delayed_click(window.get_by_label(replace));
            click(&mut window, replace);
            // The button was disabled when this second request was made.
            window.get_by_label(replace).click_accesskit();
            complete_save(&mut window)?;
            if parked {
                window.get_by_label(replace).click_accesskit();
            } else {
                window.event(press);
            }
            window.run();
            assert!(
                window.state().job.is_none(),
                "retried without showing the result"
            );
            let lab = &window.state().lab;
            assert_eq!(lab.work.made, mine);
            let saved = Shelf::open_app(path.clone()).0;
            if retry {
                assert!(lab.said.as_ref().is_some_and(Result::is_ok));
                assert_eq!(saved.namesake(&mine), Some(&mine));
            } else {
                assert!(
                    lab.said.as_ref().is_some_and(Result::is_err),
                    "parked {parked}"
                );
                assert_eq!(std::fs::read(&path)?, before);
                assert_eq!(saved.namesake(&mine), Some(&theirs));
            }
        }
    }
    Ok(())
}

fn closes_without_a_question(mut window: Window, late_action: &str) {
    close_requested(&mut window);
    assert!(sent(&window, &egui::ViewportCommand::CancelClose));
    assert!(sent(&window, &egui::ViewportCommand::Close));
    let before = Arc::clone(&window.state().lab.work.made);
    window.get_by_label(late_action).click_accesskit();
    close_requested(&mut window);
    assert!(window.state().job.is_none());
    assert_eq!(window.state().lab.work.made, before);
    assert!(!sent(&window, &egui::ViewportCommand::CancelClose));
    assert!(!sent(&window, &egui::ViewportCommand::Close));
}

#[test]
fn loading_the_current_preset_leaves_a_fresh_instrument_untouched() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab load preset");
    click(&mut window, "Ride · Bow · Bright");
    closes_without_a_question(window, "Lab save to the app");
    Ok(())
}

#[test]
fn loading_the_current_preset_keeps_a_simultaneous_listen() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab load preset");
    let actions = ["Ride · Bow · Bright", "Lab listen"]
        .map(|label| delayed_click(window.get_by_label(label)));
    window.state_mut().audio.calls.clear();
    window.input_mut().events.extend(actions);
    window.run();
    assert_eq!(
        window.state().audio.calls,
        [Heard::Listen(Some(Articulation::RideBow))]
    );
    Ok(())
}

#[test]
fn choosing_another_sound_keeps_the_same_instrument_allocation() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab duplicate sound");
    let shown = Arc::clone(&window.state().lab.work.made);
    assert_eq!(window.state().lab.work.chosen, 1);
    click(&mut window, "Lab sound Bright");
    assert_eq!(window.state().lab.work.chosen, 0);
    assert!(Arc::ptr_eq(&shown, &window.state().lab.work.made));
    Ok(())
}

#[test]
fn a_fresh_or_saved_lab_can_close_without_a_question() -> TestResult {
    closes_without_a_question(shown()?, "Lab save to the app");
    let mut window = shown()?;
    click(&mut window, "Lab save to the app");
    complete_save(&mut window)?;
    closes_without_a_question(window, "Lab duplicate sound");
    Ok(())
}

#[test]
fn a_save_result_reaches_the_next_frame_if_egui_cannot_draw_a_second_pass() -> TestResult {
    let mut window = shown()?;
    // Let the worker wake a different window so it cannot hide a missed repaint here.
    let lab = &window.state().lab;
    let (job, reply) = Save::List(syzygy::maker_footer::Choice::Keep).prepare(
        &egui::Context::default(),
        &lab.files,
        &lab.work,
    );
    window.state_mut().job = Some(job);
    window.state_mut().lab.saving = Some(reply);
    window.run();
    window
        .ctx
        .options_mut(|options| options.max_passes = std::num::NonZeroUsize::MIN);
    complete_save(&mut window)?;
    let root = window
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .ok_or("no root window")?;
    assert!(root.repaint_delay.is_zero());
    window.step();
    window.get_by_label("My Ride is saved in the app. Rebuild Syzygy to use these changes.");
    assert!(window.state().job.is_none());
    Ok(())
}

#[test]
fn later_edits_clear_the_success_message() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab save to the app");
    complete_save(&mut window)?;
    let message = "My Ride is saved in the app. Rebuild Syzygy to use these changes.";
    window.get_by_label(message);
    click(&mut window, "Lab duplicate sound");
    assert!(window.query_by_label(message).is_none());
    Ok(())
}

#[test]
fn a_narrow_lab_keeps_the_whole_preset_browser_within_reach() -> TestResult {
    for width in [320., 400., 520., 640.] {
        let mut window = shown()?;
        window.set_size(egui::vec2(width, 520.));
        window.run();
        click(&mut window, "New instrument");
        click(&mut window, "Hi-hat presets");
        let screen = window.ctx.content_rect();
        for label in [
            "Hi-hat · Pedal · Chick",
            "Hi-hat · Foot splash",
            "Hi-hat · Bow · Open",
        ] {
            window.get_by_label(label).scroll_to_me();
            window.run();
            let rect = window.get_by_label(label).rect();
            assert!(
                screen.contains_rect(rect),
                "{label} {rect:?} outside {screen:?}"
            );
        }
        click(&mut window, "Hi-hat · Bow · Open");
        assert_eq!(
            window.state().lab.heard().articulation,
            Some(Articulation::HatBowOpen)
        );
    }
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
    complete_save(&mut window)?;
    let lab = &window.state().lab;
    let kept = lab.files.shelf.own().first().ok_or("lost the save")?;
    let mut design = kept.sounds.get(0).design;
    let stick = syzygy_document::fixtures::knob(&mut design, "stick")?;
    assert!((*stick - 0.4).abs() < 1e-6);
    window.get_by_label("My Ride is saved in the app. Rebuild Syzygy to use these changes.");
    assert!(
        window
            .get_by_label("Lab sound Bright")
            .accesskit_node()
            .is_focused()
    );
    Ok(())
}

#[test]
fn stop_takes_precedence_over_a_simultaneous_listen_only_for_that_frame() -> TestResult {
    let mut window = shown()?;
    window.state_mut().status = Some(Transport::Playing);
    window.step();
    window.get_by_label("Stop");
    window.state_mut().audio.calls.clear();
    window.get_by_label("Lab listen").click_accesskit();
    window.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    window.step();
    window.state_mut().status = Some(Transport::Stopped);
    window.step();
    assert_eq!(window.state().audio.calls, [Heard::Stop]);
    window.get_by_label("Lab listen").click_accesskit();
    window.step();
    assert_eq!(
        window.state().audio.calls,
        [Heard::Stop, Heard::Listen(Some(Articulation::RideBow))]
    );
    Ok(())
}

#[test]
fn space_can_still_stop_while_the_lab_waits_for_a_save_before_closing() -> TestResult {
    let mut window = shown()?;
    window.state_mut().status = Some(Transport::Playing);
    click(&mut window, "Lab save to the app");
    close_requested(&mut window);
    window.key_press(egui::Key::Space);
    window.step();
    assert_eq!(window.state().audio.calls.last(), Some(&Heard::Stop));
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

#[test]
fn an_old_kit_choice_cannot_reopen_the_draft_now_in_its_place() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Open");
    let old = delayed_click(window.get_by_label("Kick (the kit)"));
    window.key_press(egui::Key::Escape);
    window.run();
    let to = drag_stick(&mut window);
    window.drop_at(to);
    window.run();
    click(&mut window, "Open");
    click(&mut window, "Tom (the kit)");
    click(&mut window, "Open");
    window.get_by_label_contains("Draft 1 · My Ride");
    window.event(old);
    window.run();
    assert_eq!(window.state().lab.work.target(), Some(Instrument::Tom));
    resume(&mut window, "Draft 1 · My Ride");
    assert_eq!(window.state().lab.work.target(), None);
    Ok(())
}

#[test]
fn a_second_press_on_stop_does_not_restart_the_groove() -> TestResult {
    let mut window = shown()?;
    window.state_mut().status = Some(Transport::Playing);
    window.step();
    let press = delayed_click(window.get_by_label("Stop"));
    window.get_by_label("Stop").click_accesskit();
    window.step();
    assert_eq!(window.state().audio.calls.last(), Some(&Heard::Stop));
    window.state_mut().status = Some(Transport::Stopped);
    window.event(press);
    window.step();
    assert_ne!(window.state().audio.calls.last(), Some(&Heard::Play));
    Ok(())
}

#[test]
fn switching_instruments_during_a_drag_parks_the_value_of_the_held_knob() -> TestResult {
    let mut window = shown()?;
    let before = window.state().lab.work.selected().design;
    let to = drag_stick(&mut window);
    assert!(window.ctx.dragged_id().is_some());
    window.get_by_label("Open").click_accesskit();
    window.run();
    window.get_by_label("Kick (the kit)").click_accesskit();
    window.run();
    window.drop_at(to);
    window.run();
    assert_eq!(window.state().lab.work.target(), Some(Instrument::Kick));
    click(&mut window, "Open");
    resume(&mut window, "Draft 1 · My Ride");
    assert_ne!(before, window.state().lab.work.selected().design);
    Ok(())
}

#[test]
fn a_delayed_listen_stays_with_its_side_of_a_comparison() -> TestResult {
    let mut window = shown()?;
    let old = delayed_click(window.get_by_label("Lab listen"));
    click(&mut window, "Comparison sound");
    click(&mut window, "Ride · Bell · Ping");
    window.state_mut().audio.calls.clear();
    window.event(old);
    window.run();
    assert_eq!(window.state().audio.calls, []);
    click(&mut window, "Lab listen");
    assert_eq!(
        window.state().audio.calls,
        [Heard::Listen(Some(Articulation::RideBell))]
    );
    Ok(())
}

#[test]
fn comparing_the_same_kit_slot_does_not_transfer_a_listen_to_the_saved_sound() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Open");
    click(&mut window, "Ride (the kit)");
    let to = drag_stick(&mut window);
    window.drop_at(to);
    window.run();
    let draft = window.state().lab.heard().design;
    let old = delayed_click(window.get_by_label("Lab listen"));
    click(&mut window, "Comparison sound");
    click(&mut window, "Ride · Bow · Bright");
    assert_ne!(window.state().lab.heard().design, draft);
    window.state_mut().audio.calls.clear();
    window.event(old);
    window.run();
    assert_eq!(window.state().audio.calls, []);
    click(&mut window, "Lab listen");
    assert_eq!(
        window.state().audio.calls,
        [Heard::Listen(Some(Articulation::RideBow))]
    );
    Ok(())
}

#[test]
fn opening_a_kit_instrument_by_key_returns_focus_to_open() -> TestResult {
    let mut window = shown()?;
    window.get_by_label("Open").focus();
    window.run();
    window.key_press(egui::Key::Enter);
    window.run();
    window.get_by_label("Tom (the kit)").focus();
    window.run();
    window.key_press(egui::Key::Enter);
    window.run();
    assert_eq!(window.state().lab.work.target(), Some(Instrument::Tom));
    assert!(window.get_by_label("Open").accesskit_node().is_focused());
    Ok(())
}

#[test]
fn the_lab_keeps_the_keyboard_on_play_and_stop_without_repeating_either() -> TestResult {
    for key in [egui::Key::Enter, egui::Key::Space] {
        let mut window = shown()?;
        window.get_by_label("Play").focus();
        window.run();
        window.state_mut().audio.calls.clear();
        window.key_down(key);
        window.step();
        window.state_mut().status = Some(Transport::Playing);
        window.run_steps(3);
        assert!(window.get_by_label("Stop").accesskit_node().is_focused());
        window.key_down(key);
        window.step();
        assert_eq!(window.state().audio.calls, [Heard::Play]);
        window.key_up(key);
        window.step();
        window.key_press(key);
        window.run_steps(3);
        assert_eq!(window.state().audio.calls, [Heard::Play, Heard::Stop]);
    }
    Ok(())
}

#[test]
fn an_old_discard_cannot_close_a_later_sound_lab_draft() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab duplicate sound");
    close_requested(&mut window);
    window.run();
    let old = delayed_click(window.get_by_label("Discard and close"));
    click(&mut window, "Keep editing");
    click(&mut window, "Lab duplicate sound");
    close_requested(&mut window);
    window.run();
    window.event(old);
    window.step();
    assert!(!sent(&window, &egui::ViewportCommand::Close));
    window.get_by_label("Discard and close").click_accesskit();
    window.step();
    assert!(sent(&window, &egui::ViewportCommand::Close));
    Ok(())
}

#[test]
fn open_does_not_redirect_a_simultaneous_listen_in_the_lab() -> TestResult {
    let mut window = shown()?;
    window.state_mut().status = Some(Transport::Playing);
    window.step();
    click(&mut window, "Open");
    let press = delayed_click(window.get_by_label("Lab listen"));
    let open = delayed_click(window.get_by_label("Kick (the kit)"));
    window.state_mut().audio.calls.clear();
    window.input_mut().events.extend([press, open]);
    window.run();
    assert_eq!(window.state().lab.work.target(), Some(Instrument::Kick));
    assert_eq!(window.state().audio.calls, [Heard::Accepted]);
    window.state_mut().audio.calls.clear();
    click(&mut window, "Lab listen");
    assert_eq!(
        window.state().audio.calls,
        [Heard::Listen(Some(Articulation::Kick))]
    );
    Ok(())
}

#[test]
fn replacing_a_saved_instrument_needs_a_press_on_the_current_draft() -> TestResult {
    let mut window = shown()?;
    let path = window.state().folder.path().join("instruments.json");
    for label in ["New instrument", "Kick · Tight", "Lab save to the app"] {
        click(&mut window, label);
    }
    complete_save(&mut window)?;
    window.run();
    click(&mut window, "Lab colour brown");
    let replace = "Lab replace my kick in the app";
    let stale = delayed_click(window.get_by_label(replace));
    let before = std::fs::read(&path)?;
    click(&mut window, "Lab colour forest");
    window.event(stale);
    window.run();
    assert!(window.state().job.is_none());
    assert_eq!(std::fs::read(&path)?, before);
    click(&mut window, replace);
    complete_save(&mut window)?;
    window.run();
    let shelf = Shelf::open_app(path).0;
    assert_eq!(
        shelf.own().first().ok_or("lost Kick")?.tint,
        syzygy_document::instrument::Tint::Forest
    );
    Ok(())
}

#[test]
fn an_old_listen_cannot_follow_a_preset_change_in_the_same_sound() -> TestResult {
    let mut window = shown()?;
    window.state_mut().status = Some(Transport::Playing);
    window.step();
    let old = delayed_click(window.get_by_label("Lab listen"));
    click(&mut window, "Lab load preset");
    click(&mut window, "Ride · Bell · Ping");
    assert_eq!(
        window.state().lab.heard().articulation,
        Some(Articulation::RideBell)
    );
    window.state_mut().audio.calls.clear();
    window.event(old);
    window.run();
    assert_eq!(window.state().audio.calls, []);
    click(&mut window, "Lab listen");
    assert_eq!(
        window.state().audio.calls,
        [Heard::Listen(Some(Articulation::RideBell))]
    );
    Ok(())
}

#[test]
fn a_sound_list_change_cannot_reach_a_simultaneous_replace() -> TestResult {
    let centre = Some(Articulation::TomHighCentre);
    let edge = Some(Articulation::TomHighEdge);
    for (menu, action, expected) in [
        (None, "Lab remove the sound", vec![centre]),
        (None, "Lab duplicate sound", vec![centre; 3]),
        (
            Some("Lab add from kit"),
            "Tom · High · Edge",
            vec![centre, centre, edge],
        ),
    ] {
        let mut window = shown()?;
        let path = window.state().folder.path().join("instruments.json");
        for label in [
            "New instrument",
            "Tom presets",
            "Tom · High · Centre",
            "Lab duplicate sound",
            "Lab save to the app",
        ] {
            click(&mut window, label);
        }
        complete_save(&mut window)?;
        window.run();
        click(&mut window, "Lab colour brown");
        let replace = "Lab replace my tom in the app";
        let before = std::fs::read(&path)?;
        if let Some(label) = menu {
            click(&mut window, label);
        }
        let actions = [action, replace].map(|label| delayed_click(window.get_by_label(label)));
        window.input_mut().events.extend(actions);
        window.run();
        assert_eq!(window.state().lab.work.made.sounds.count(), expected.len());
        assert!(window.state().job.is_none(), "{action}");
        assert!(std::fs::read(&path)? == before);
        click(&mut window, replace);
        complete_save(&mut window)?;
        window.run();
        let shelf = Shelf::open_app(path).0;
        let saved = shelf.own().first().ok_or("lost Tom")?;
        let strokes: Vec<_> = saved
            .sounds
            .iter()
            .map(|sound| sound.articulation)
            .collect();
        assert_eq!(strokes, expected, "{action}");
    }
    Ok(())
}

#[test]
fn loading_a_preset_never_saves_or_listens_on_behalf_of_the_previous_sound() -> TestResult {
    let mut window = shown()?;
    window.state_mut().status = Some(Transport::Playing);
    window.step();
    click(&mut window, "Lab load preset");
    let actions = ["Ride · Bell · Ping", "Lab listen", "Lab save to the app"]
        .map(|label| delayed_click(window.get_by_label(label)));
    window.state_mut().audio.calls.clear();
    window.input_mut().events.extend(actions);
    window.run();
    assert_eq!(
        window.state().lab.heard().articulation,
        Some(Articulation::RideBell)
    );
    assert!(window.state().job.is_none());
    assert_eq!(window.state().audio.calls, [Heard::Accepted]);
    click(&mut window, "Lab listen");
    assert_eq!(
        window.state().audio.calls.last(),
        Some(&Heard::Listen(Some(Articulation::RideBell)))
    );
    click(&mut window, "Lab save to the app");
    complete_save(&mut window)?;
    Ok(())
}

#[test]
fn a_disabled_click_cannot_copy_after_keeping_a_draft() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab duplicate sound");
    close_requested(&mut window);
    window.run();
    let button = window.get_by_label("Copy code");
    assert!(button.accesskit_node().is_disabled());
    let old = delayed_click(button);
    click(&mut window, "Keep editing");
    check_copy_click(&mut window, old);
    Ok(())
}

#[test]
fn a_late_copy_does_not_copy_the_newly_selected_sound() -> TestResult {
    let mut window = shown()?;
    for label in ["Open", "Ride (the kit)"] {
        click(&mut window, label);
    }
    let old = delayed_click(window.get_by_label("Copy code"));
    let before = window.state().lab.work.selected().design;
    click(&mut window, "Lab sound Bow · Dark");
    let after = window.state().lab.work.selected().design;
    assert_ne!(before, after);
    check_copy_click(&mut window, old);
    Ok(())
}

fn copied_text(window: &Window) -> Vec<&str> {
    window
        .output()
        .platform_output
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            egui::OutputCommand::CopyText(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn check_copy_click(window: &mut Window, old: egui::Event) {
    let after = window.state().lab.work.selected().design;
    window.event(old);
    window.step();
    assert_eq!(copied_text(window), [] as [&str; 0]);
    window.get_by_label("Copy code").click_accesskit();
    window.step();
    assert_eq!(copied_text(window), [super::code(after)]);
}

#[test]
fn a_reader_finishing_a_knob_with_listen_hears_one_hit() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab stick");
    window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    window.event(egui::Event::Text("40".into()));
    window.run();
    window.state_mut().audio.calls.clear();
    window.get_by_label("Lab listen").click_accesskit();
    window.run();
    assert_eq!(
        window.state().audio.calls,
        [Heard::Accepted, Heard::Listen(Some(Articulation::RideBow))]
    );
    Ok(())
}

#[test]
fn raw_pointer_copy_keeps_its_target_when_the_kit_save_button_appears() -> TestResult {
    let mut window = shown()?;
    for label in ["Open", "Ride (the kit)", "Lab stick"] {
        click(&mut window, label);
    }
    window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    window.event(egui::Event::Text("40".into()));
    window.run();
    assert!(window.query_by_label("Save Ride to the kit").is_none());
    let pos = window.get_by_label("Copy code").rect().right_center() - egui::vec2(5., 0.);
    window.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        window.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    let mut copies = Vec::new();
    for _ in 0..5 {
        window.step();
        assert!(window.state().job.is_none());
        copies.extend(copied_text(&window).into_iter().map(str::to_owned));
    }
    assert_eq!(
        copies,
        [super::code(window.state().lab.work.selected().design)]
    );
    Ok(())
}

#[test]
fn stop_after_a_number_cancels_the_waiting_play() -> TestResult {
    use syzygy::transport::Command;
    for reader in [false, true] {
        let mut w = shown()?;
        w.run();
        click(&mut w, "Lab stick");
        w.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        w.event(egui::Event::Text("40".into()));
        w.run();
        assert!(w.ctx.text_edit_focused());
        // Simulate a Play whose first attempted delivery was refused.
        let before = Instant::now()
            .checked_sub(RETRY_INTERVAL * 3)
            .ok_or("clock")?;
        let state = w.state_mut();
        state.audio.calls.clear();
        state.audio.refuse = true;
        state
            .lab
            .playback
            .press(&mut state.audio, Command::Play, before);
        state
            .lab
            .playback
            .deliver(&mut state.audio, state.status, before, super::Press::None);
        assert_eq!(state.audio.calls, [] as [Heard; 0]);
        // Keep the new mix in the queue when first drawing Stop.
        state.lab.refresh(false);
        state.audio.refuse = true;
        w.step();
        assert_eq!(w.state().audio.calls, [] as [Heard; 0]);
        let stop = w.get_by_label("Stop");
        if reader {
            stop.click_accesskit();
        } else {
            let at = stop.rect().center();
            w.drag_at(at);
            w.run_steps(2);
            assert!(!w.state().audio.calls.contains(&Heard::Play));
            w.drop_at(at);
        }
        w.run_steps(4);
        let calls = &w.state().audio.calls;
        assert!(calls.contains(&Heard::Stop), "{calls:?}");
        assert!(!calls.contains(&Heard::Play), "{calls:?}");
    }
    Ok(())
}

#[test]
fn disabled_lab_controls_stay_inactive_after_keeping_the_draft() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab duplicate sound");
    close_requested(&mut window);
    window.run();
    let knob = window.get_by_label("Lab stick");
    assert!(knob.accesskit_node().is_disabled());
    let old = reader::delayed_value(knob, 0.4);
    let listen = delayed_click(window.get_by_label("In the groove"));
    click(&mut window, "Keep editing");
    let before = window.state().lab.work.selected().design;
    window.event(old);
    window.event(listen);
    window.run();
    assert!(!window.state().lab.in_groove);
    assert_eq!(window.state().lab.work.selected().design, before);
    window.get_by_label("Lab stick").set_value_accesskit(0.4);
    window.run();
    assert_ne!(window.state().lab.work.selected().design, before);
    Ok(())
}

#[test]
fn an_enabled_stop_survives_the_end_of_a_lab_save() -> TestResult {
    for reader in [true, false] {
        let mut window = shown()?;
        click(&mut window, "Play");
        window.state_mut().status = Some(Transport::Playing);
        click(&mut window, "Lab save to the app");
        let stop = window.get_by_label("Stop");
        assert!(!stop.accesskit_node().is_disabled());
        let at = stop.rect().center();
        let press = delayed_click(stop);
        if !reader {
            window.drag_at(at);
            window.step();
        }
        complete_save(&mut window)?;
        // A harness frame lasts 250 ms. Release on the next one so
        // the press is still a click, even when saving requests a repaint.
        assert!(window.get_by_label("Stop").rect().contains(at));
        window.state_mut().audio.calls.clear();
        if reader {
            window.event(press);
        } else {
            window.drop_at(at);
        }
        window.run();
        assert_eq!(window.state().audio.calls, [Heard::Stop]);
    }
    Ok(())
}

#[test]
fn keep_editing_returns_the_keyboard_to_the_lab_knob() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab duplicate sound");
    window
        .get_by_role_and_label(egui::Role::Slider, "Lab stick")
        .focus();
    window.run();
    close_requested(&mut window);
    window.run();
    click(&mut window, "Keep editing");
    assert!(
        window
            .get_by_role_and_label(egui::Role::Slider, "Lab stick")
            .accesskit_node()
            .is_focused()
    );
    let before = window.state().lab.work.selected().design;
    window.key_press(egui::Key::ArrowLeft);
    window.run();
    assert_ne!(window.state().lab.work.selected().design, before);
    Ok(())
}

#[test]
fn keep_editing_returns_enter_to_the_interrupted_lab_button() -> TestResult {
    let mut window = shown()?;
    click(&mut window, "Lab duplicate sound");
    let count = window.state().lab.work.made.sounds.count();
    window.get_by_label("Lab duplicate sound").focus();
    window.run();
    assert!(
        window
            .get_by_label("Lab duplicate sound")
            .accesskit_node()
            .is_focused()
    );
    close_requested(&mut window);
    window.run();
    click(&mut window, "Keep editing");
    window.key_press(egui::Key::Enter);
    window.run();
    assert_eq!(window.state().lab.work.made.sounds.count(), count + 1);
    Ok(())
}

fn slow_bell() -> Result<Window, Box<dyn Error>> {
    let mut w = shown()?;
    w.state_mut().delay_synthesis = true;
    w.state_mut().audio.calls.clear();
    click(&mut w, "Comparison sound");
    click(&mut w, "Ride · Bell · Ping");
    assert!(w.state().synthesis.is_some());
    assert_eq!(w.state().audio.calls, []);
    assert!(!w.state().lab.playback.busy());
    Ok(w)
}

fn finish_sound(w: &mut Window) -> TestResult {
    w.state_mut().synthesis.take().ok_or("no synthesis")?();
    w.step();
    Ok(())
}

#[test]
fn slow_comparisons_offer_only_the_last_groove_before_listen() -> TestResult {
    let mut w = slow_bell()?;
    click(&mut w, "In the groove");
    click(&mut w, "Lab playing technique");
    click(&mut w, "Ride · Edge");
    click(&mut w, "Lab listen");
    finish_sound(&mut w)?;
    assert_eq!(w.state().audio.calls, []);
    w.state_mut().audio.refuse = true;
    finish_sound(&mut w)?;
    assert_eq!(w.state().audio.calls, []);
    w.run_steps(3);
    assert_eq!(
        w.state().audio.calls,
        [Heard::Accepted, Heard::Listen(Some(Articulation::RideEdge))]
    );
    assert!(w.state().audio.mixed.pattern().tracks.len() > 1);
    Ok(())
}

#[test]
fn play_waits_for_the_bell_but_stop_and_device_loss_both_cancel_it() -> TestResult {
    for cancel in [None, Some("Stop"), Some("device"), Some("close")] {
        let mut w = slow_bell()?;
        click(&mut w, "Play");
        assert!(!w.state().lab.playback.busy());
        match cancel {
            Some("Stop") => click(&mut w, "Stop"),
            Some("device") => w.state_mut().status = None,
            Some(_) => close_requested(&mut w),
            None => (),
        }
        finish_sound(&mut w)?;
        w.run_steps(2);
        let expected: &[Heard] = match cancel {
            Some("Stop") => &[Heard::Stop, Heard::Accepted],
            Some(_) => &[],
            None => &[Heard::Accepted, Heard::Play],
        };
        assert_eq!(w.state().audio.calls, expected, "{cancel:?}");
    }
    Ok(())
}

#[test]
fn a_save_and_a_listen_can_complete_in_either_order() -> TestResult {
    for save_first in [true, false] {
        let mut w = slow_bell()?;
        click(&mut w, "Lab listen");
        click(&mut w, "Lab save to the app");
        assert!(w.state().job.is_some());
        if save_first {
            complete_save(&mut w)?;
            finish_sound(&mut w)?;
        } else {
            finish_sound(&mut w)?;
            complete_save(&mut w)?;
        }
        w.run_steps(2);
        assert_eq!(
            w.state().audio.calls,
            [Heard::Accepted, Heard::Listen(Some(Articulation::RideBell))]
        );
    }
    Ok(())
}

#[test]
fn intermediate_edits_never_evict_the_still_playing_ride() -> TestResult {
    let mut w = slow_bell()?;
    let ride = w.state().audio.mixed.sound(0).ok_or("no Ride")?.clone();
    click(&mut w, "Comparison sound");
    click(&mut w, "Ride · Bow · Dark");
    click(&mut w, "This instrument");
    assert_eq!(
        w.state().audio.calls.as_slice(),
        [Heard::Accepted, Heard::Listen(Some(Articulation::RideBow))]
    );
    finish_sound(&mut w)?;
    assert!(w.state().synthesis.is_none());
    assert!(
        w.state()
            .audio
            .mixed
            .sound(0)
            .is_some_and(|b| b.is_same(&ride))
    );
    Ok(())
}

#[test]
fn returning_to_a_finished_comparison_never_needs_another_worker() -> TestResult {
    for (finished_first, new_backing) in [(false, false), (true, false), (false, true)] {
        let mut w = slow_bell()?;
        if finished_first {
            w.state_mut().synthesis.take().ok_or("no Bell")?();
        }
        let lab = &mut w.state_mut().lab;
        lab.comparison = Comparison::Own(Instrument::Ride);
        lab.in_groove = new_backing;
        lab.refresh(true);
        w.step();
        if !finished_first {
            finish_sound(&mut w)?;
        }
        if new_backing {
            finish_sound(&mut w)?;
        }
        w.state_mut().audio.calls.clear();
        click(&mut w, "Comparison sound");
        click(&mut w, "Ride · Bell · Ping");
        assert_eq!(
            w.state().audio.calls,
            [Heard::Accepted, Heard::Listen(Some(Articulation::RideBell))],
            "finished first {finished_first}, groove {new_backing}"
        );
        assert!(w.state().synthesis.is_none());
    }
    Ok(())
}

#[test]
fn the_accepted_ride_survives_a_refused_replacement() -> TestResult {
    let mut w = slow_bell()?;
    let ride = w.state().audio.mixed.sound(0).ok_or("no Ride")?.clone();
    w.state_mut().audio.refuse = true;
    finish_sound(&mut w)?;
    assert_eq!(w.state().audio.calls, []);
    let lab = &mut w.state_mut().lab;
    lab.comparison = Comparison::Kit(Preset::first(Instrument::Kick));
    lab.refresh(true);
    w.step();
    let lab = &mut w.state_mut().lab;
    lab.comparison = Comparison::Own(Instrument::Ride);
    lab.refresh(true);
    w.step();
    assert_eq!(
        w.state().audio.calls,
        [Heard::Accepted, Heard::Listen(Some(Articulation::RideBow))]
    );
    assert!(
        w.state()
            .audio
            .mixed
            .sound(0)
            .is_some_and(|b| b.is_same(&ride))
    );
    Ok(())
}

#[test]
fn hiding_the_lab_with_stop_held_cannot_release_a_pending_play() -> TestResult {
    let mut w = slow_bell()?;
    click(&mut w, "Play");
    let at = w.get_by_label("Stop").rect().center();
    w.drag_at(at);
    w.run_steps(2);
    w.state_mut().synthesis.take().ok_or("no synthesis")?();
    let ctx = w.ctx.clone();
    let mut input = egui::RawInput::default();
    input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .occluded = Some(true);
    let _ = ctx.run_logic(&input, |ctx| {
        let state = w.state_mut();
        let press = Press::current(ctx);
        assert!(press == Press::Held);
        state
            .lab
            .deliver(ctx, &mut state.audio, state.status, press, |work| {
                syzygy::preparation::start(ctx, work)
            });
    });
    assert!(!w.state().audio.calls.contains(&Heard::Play));
    w.drop_at(at);
    w.run_steps(3);
    assert_eq!(w.state().audio.calls, [Heard::Stop, Heard::Accepted]);
    Ok(())
}

#[test]
fn waiting_to_quit_blocks_play_until_the_save_fails() -> TestResult {
    let mut w = shown()?;
    click(&mut w, "Lab save to the app");
    close_requested(&mut w);
    w.step();
    assert!(w.get_by_label("Play").accesskit_node().is_disabled());
    w.state_mut().status = Some(Transport::Playing);
    w.step();
    assert!(!w.get_by_label("Stop").accesskit_node().is_disabled());
    click(&mut w, "Stop");
    assert_eq!(w.state().audio.calls.last(), Some(&Heard::Stop));
    w.state_mut().status = Some(Transport::Stopped);
    drop(w.state_mut().job.take().ok_or("lost save")?);
    w.run_steps(3);
    assert!(!w.get_by_label("Play").accesskit_node().is_disabled());
    Ok(())
}
