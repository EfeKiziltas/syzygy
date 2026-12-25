//! The macOS menu bar, built with `muda`.
//!
//! Left out of the coverage measurement (see `COVERAGE.md`): it needs a real
//! macOS application. It only builds the menus and turns a click into a
//! [`MenuAction`] for the app; what the action does is in `app.rs`.

use std::cell::RefCell;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{
    AboutMetadata, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Result, Submenu,
};
use syzygy_audio::Start;

use crate::menu::MenuAction;

/// Makes a submenu titled `title` holding `items`.
fn submenu(title: &str, items: &[&dyn IsMenuItem]) -> Result<Submenu> {
    Submenu::with_items(title, true, items)
}

/// Builds the menu bar and installs it as the application menu.
///
/// Returns where menu clicks arrive. Every click also asks `ctx` for a frame,
/// because the window sleeps while nothing changes.
///
/// # Errors
///
/// Returns the `muda` error if a menu could not be built.
pub fn install(ctx: &egui::Context) -> Result<Receiver<MenuAction>> {
    let command = Modifiers::META;
    let command_shift = Modifiers::META | Modifiers::SHIFT;
    let about = AboutMetadata {
        name: Some("Syzygy".to_owned()),
        version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        ..AboutMetadata::default()
    };
    let separator = PredefinedMenuItem::separator;
    // What each item asks for, found again by the id that muda gives the item.
    let actions = RefCell::new(Vec::new());
    // A menu item for `action`, with `shortcut` (modifiers and key) if it has one.
    let item = |label: &str, action: MenuAction, shortcut: Option<(Modifiers, Code)>| {
        let accelerator = shortcut.map(|(modifiers, code)| Accelerator::new(modifiers, code));
        let item = MenuItem::new(label, true, accelerator);
        actions.borrow_mut().push((item.id().clone(), action));
        item
    };

    let app = submenu(
        "Syzygy",
        &[
            &PredefinedMenuItem::about(Some("About Syzygy"), Some(about)),
            &separator(),
            &PredefinedMenuItem::services(None),
            &separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &separator(),
            // Not the predefined Quit: that one ends the process without asking
            // the window, so unsaved changes would be lost.
            &item("Quit Syzygy", MenuAction::Quit, Some((command, Code::KeyQ))),
        ],
    )?;
    let file = submenu(
        "File",
        &[
            &item("Open…", MenuAction::Open, Some((command, Code::KeyO))),
            &item("Save", MenuAction::Save, Some((command, Code::KeyS))),
            &item(
                "Save As…",
                MenuAction::SaveAs,
                Some((command_shift, Code::KeyS)),
            ),
            &separator(),
            &item(
                "Export MIDI…",
                MenuAction::ExportMidi,
                Some((command, Code::KeyE)),
            ),
            &item(
                "Export WAV…",
                MenuAction::ExportWav,
                Some((command_shift, Code::KeyE)),
            ),
            &item("Export Overview…", MenuAction::ExportOverview, None),
        ],
    )?;
    let starts = Start::ALL.map(|start| item(start.name(), MenuAction::NewInstrument(start), None));
    let starts = starts.each_ref().map(|start| start as &dyn IsMenuItem);
    let new_instrument = submenu("New Instrument", &starts)?;
    // No Cut, Copy, Paste or Select All: those keys reach the
    // text fields through egui, and a menu item would take them first. Undo and
    // Redo are taken here too; the app hands them to a text field that has the
    // keyboard (see `forward_text_undo` in `app.rs`).
    let edit = submenu(
        "Edit",
        &[
            &item("Undo", MenuAction::Undo, Some((command, Code::KeyZ))),
            &item("Redo", MenuAction::Redo, Some((command_shift, Code::KeyZ))),
            &separator(),
            &new_instrument,
        ],
    )?;
    // No accelerator: Space is handled by the window, which leaves it to a text
    // field that has focus. A menu shortcut would take it from the field.
    let playback = submenu(
        "Playback",
        &[&item("Play / Stop", MenuAction::TogglePlay, None)],
    )?;
    let window = submenu(
        "Window",
        &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::zoom(None),
            &separator(),
            &PredefinedMenuItem::bring_all_to_front(None),
        ],
    )?;
    let help = submenu(
        "Help",
        &[&item("Syzygy on GitHub", MenuAction::OpenWebsite, None)],
    )?;

    let menu = Menu::with_items(&[&app, &file, &edit, &playback, &window, &help])?;
    menu.init_for_nsapp();
    window.set_as_windows_menu_for_nsapp();
    help.set_as_help_menu_for_nsapp();
    // The application owns the menu from here on and it lives as long as the process.
    std::mem::forget(menu);

    let actions = actions.into_inner();
    let (sender, receiver) = channel();
    let ctx = ctx.clone();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        if let Some((_, action)) = actions.iter().find(|(id, _)| id == event.id()) {
            // The app may be gone while the process shuts down; nothing to do then.
            if sender.send(*action).is_ok() {
                ctx.request_repaint();
            }
        }
    })));
    Ok(receiver)
}
