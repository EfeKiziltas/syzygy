//! Application and Window menus shared by the two macOS executables.

use std::sync::Arc;

use eframe::egui;
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{
    AboutMetadata, IsMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Result,
    Submenu,
};

/// Keep the native menu alive for the lifetime of the window. Dropping
/// muda's menu removes it from the application.
pub struct MenuBar {
    _menu: Menu,
}

impl MenuBar {
    /// Ask Sound Lab to finish any save and check all drafts on Quit.
    ///
    /// # Errors
    ///
    /// As for [`Self::install`].
    pub fn for_lab(ctx: &egui::Context) -> Result<Self> {
        Self::install(ctx, "Syzygy Sound Lab", &[], None, |_| {})
    }

    /// Send Quit through the window's close path, including when minimised.
    /// The default macOS Quit calls `terminate:` directly, bypassing pending
    /// edits and background saves. Pass other clicks to `on_item`.
    ///
    /// # Errors
    ///
    /// Returns the native menu error if a menu or item could not be added.
    pub fn install(
        ctx: &egui::Context,
        name: &str,
        items: &[&dyn IsMenuItem],
        help: Option<&Submenu>,
        on_item: impl Fn(&MenuId) + Send + Sync + 'static,
    ) -> Result<Self> {
        let shortcut = Accelerator::new(Modifiers::META, Code::KeyQ);
        let quit = MenuItem::new(format!("Quit {name}"), true, Some(shortcut));
        let app = application(name, &quit)?;
        let window = window_menu()?;
        let menu = Menu::with_items(&[&app])?;
        menu.append_items(items)?;
        menu.append(&window)?;
        if let Some(help) = help {
            menu.append(help)?;
        }
        menu.init_for_nsapp();
        window.set_as_windows_menu_for_nsapp();
        if let Some(help) = help {
            help.set_as_help_menu_for_nsapp();
        }
        let quit = quit.id().clone();
        let window = ctx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id() == &quit {
                window.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                on_item(event.id());
            }
        })));
        Ok(Self { _menu: menu })
    }
}

impl Drop for MenuBar {
    fn drop(&mut self) {
        MenuEvent::set_event_handler(None);
    }
}

/// The menu under the name of the application.
fn application(name: &str, quit: &MenuItem) -> Result<Submenu> {
    let about = AboutMetadata {
        name: Some(name.to_owned()),
        version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        ..AboutMetadata::default()
    };
    let separator = PredefinedMenuItem::separator;
    Submenu::with_items(
        name,
        true,
        &[
            &PredefinedMenuItem::about(Some(&format!("About {name}")), Some(about)),
            &separator(),
            &PredefinedMenuItem::services(None),
            &separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &separator(),
            quit,
        ],
    )
}

/// What macOS has in every window menu.
fn window_menu() -> Result<Submenu> {
    Submenu::with_items(
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::zoom(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::bring_all_to_front(None),
        ],
    )
}
