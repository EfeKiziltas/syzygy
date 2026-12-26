//! The macOS menu bar, built with `muda`.
//!
//! Left out of the coverage measurement (see `COVERAGE.md`): it needs a real
//! macOS application. It only builds the menus and turns a click into a
//! [`MenuAction`] for the app; what the action does is in `app.rs`.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{
    AboutMetadata, IsMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Result,
    Submenu,
};
use syzygy_document::instrument::kit::Kit;
use syzygy_engine::Instrument;

use crate::menu::{Export, MenuAction};

/// The modifier of a shortcut.
const COMMAND: Modifiers = Modifiers::META;
/// The modifiers of a shortcut with Shift.
const COMMAND_SHIFT: Modifiers = Modifiers::META.union(Modifiers::SHIFT);

/// What each item asks for, found again by the id that muda gives the item.
#[derive(Default)]
struct Actions(Vec<(MenuId, MenuAction)>);

impl Actions {
    /// A menu item for `action`, with `shortcut` (modifiers and key) if it has one.
    fn item(
        &mut self,
        label: &str,
        action: MenuAction,
        shortcut: Option<(Modifiers, Code)>,
    ) -> MenuItem {
        let accelerator = shortcut.map(|(modifiers, code)| Accelerator::new(modifiers, code));
        let item = MenuItem::new(label, true, accelerator);
        self.0.push((item.id().clone(), action));
        item
    }
}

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
    let mut actions = Actions::default();
    let app = app_menu(&mut actions)?;
    let file = file_menu(&mut actions)?;
    let edit = edit_menu(&mut actions)?;
    let playback = playback_menu(&mut actions)?;
    let window = window_menu()?;
    let help = help_menu(&mut actions)?;

    let menu = Menu::with_items(&[&app, &file, &edit, &playback, &window, &help])?;
    menu.init_for_nsapp();
    window.set_as_windows_menu_for_nsapp();
    help.set_as_help_menu_for_nsapp();
    // The application owns the menu from here on and it lives as long as the process.
    std::mem::forget(menu);

    Ok(forward_clicks(ctx, actions))
}

/// The menu under the name of the application.
fn app_menu(actions: &mut Actions) -> Result<Submenu> {
    let about = AboutMetadata {
        name: Some("Syzygy".to_owned()),
        version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        ..AboutMetadata::default()
    };
    let separator = PredefinedMenuItem::separator;
    submenu(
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
            &actions.item("Quit Syzygy", MenuAction::Quit, Some((COMMAND, Code::KeyQ))),
        ],
    )
}

/// Opening, saving and exporting.
fn file_menu(actions: &mut Actions) -> Result<Submenu> {
    let menu = submenu(
        "File",
        &[
            &actions.item("Open…", MenuAction::Open, Some((COMMAND, Code::KeyO))),
            &actions.item("Save", MenuAction::Save, Some((COMMAND, Code::KeyS))),
            &actions.item(
                "Save As…",
                MenuAction::SaveAs,
                Some((COMMAND_SHIFT, Code::KeyS)),
            ),
            &PredefinedMenuItem::separator(),
        ],
    )?;
    for format in Export::ALL {
        let (label, shortcut) = match format {
            Export::Midi => (format.label(), Some((COMMAND, Code::KeyE))),
            Export::Wav => (format.label(), Some((COMMAND_SHIFT, Code::KeyE))),
            Export::Overview => ("Export Overview…", None),
        };
        menu.append(&actions.item(label, MenuAction::Export(format), shortcut))?;
    }
    Ok(menu)
}

/// Undo, Redo and the new instruments.
fn edit_menu(actions: &mut Actions) -> Result<Submenu> {
    // No Cut, Copy, Paste or Select All: those keys reach the
    // text fields through egui, and a menu item would take them first. Undo and
    // Redo are taken here too; the app hands them to a text field that has the
    // keyboard (see `forward_text_undo` in `app/input.rs`).
    submenu(
        "Edit",
        &[
            &actions.item("Undo", MenuAction::Undo, Some((COMMAND, Code::KeyZ))),
            &actions.item("Redo", MenuAction::Redo, Some((COMMAND_SHIFT, Code::KeyZ))),
            &PredefinedMenuItem::separator(),
            &new_instrument_menu(actions)?,
        ],
    )
}

/// The same families and sound choices as in the window.
fn new_instrument_menu(actions: &mut Actions) -> Result<Submenu> {
    let kit = Kit::shipped();
    let menu = submenu("New Instrument", &[])?;
    for instrument in Instrument::ALL {
        let family = submenu(instrument.name(), &[])?;
        for start in kit.presets(instrument) {
            let label = start.sound(kit).kit_label();
            family.append(&actions.item(&label, MenuAction::NewInstrument(start), None))?;
        }
        menu.append(&family)?;
    }
    Ok(menu)
}

/// Play and Stop.
fn playback_menu(actions: &mut Actions) -> Result<Submenu> {
    // No accelerator: Space is handled by the window, which leaves it to a text
    // field that has focus. A menu shortcut would take it from the field.
    submenu(
        "Playback",
        &[&actions.item("Play / Stop", MenuAction::TogglePlay, None)],
    )
}

/// What macOS has in every window menu.
fn window_menu() -> Result<Submenu> {
    submenu(
        "Window",
        &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::zoom(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::bring_all_to_front(None),
        ],
    )
}

/// Where to read more.
fn help_menu(actions: &mut Actions) -> Result<Submenu> {
    submenu(
        "Help",
        &[&actions.item("Syzygy on GitHub", MenuAction::OpenWebsite, None)],
    )
}

/// Turns clicks on the items into their actions, which arrive at the receiver.
fn forward_clicks(ctx: &egui::Context, actions: Actions) -> Receiver<MenuAction> {
    let (sender, receiver) = channel();
    let ctx = ctx.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        if let Some((_, action)) = actions.0.iter().find(|(id, _)| id == event.id()) {
            // The app may be gone while the process shuts down; nothing to do then.
            if sender.send(*action).is_ok() {
                ctx.request_repaint();
            }
        }
    })));
    receiver
}
