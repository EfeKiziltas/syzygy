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
    assert!(window.state().audio.calls.is_empty());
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
