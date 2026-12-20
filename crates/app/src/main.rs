//! The Syzygy desktop application.
//!
//! This file only opens the real window and connects the real sound output
//! and file dialogs to it, so it is left out of the coverage measurement (see
//! `COVERAGE.md`). Everything it connects is tested through fakes.

mod app;
mod dialogs;
mod host;
mod menu;
#[cfg(target_os = "macos")]
mod native_menu;
mod storage;
mod theme;
mod ui;

#[cfg(test)]
mod fake;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use app::DrumApp;
use host::{AudioOutput, FileRequest, Host};
use syzygy_audio::{Arrangement, AudioError, Player, StripSettings};
use syzygy_engine::Tempo;

impl AudioOutput for Player {
    fn play(&mut self) -> Result<(), AudioError> {
        Self::play(self)
    }
    fn stop(&mut self) -> Result<(), AudioError> {
        Self::stop(self)
    }
    fn set_tempo(&mut self, tempo: Tempo) -> Result<(), AudioError> {
        Self::set_tempo(self, tempo)
    }
    fn set_arrangement(&mut self, arrangement: Arrangement) -> Result<(), AudioError> {
        Self::set_arrangement(self, arrangement)
    }
    fn set_master(&mut self, settings: StripSettings) -> Result<(), AudioError> {
        Self::set_master(self, settings)
    }
    fn set_track_strip(&mut self, track: usize, settings: StripSettings) -> Result<(), AudioError> {
        Self::set_track_strip(self, track, settings)
    }
    fn position_beats(&self) -> f64 {
        Self::position_beats(self)
    }
    fn elapsed_seconds(&self) -> f64 {
        Self::elapsed_seconds(self)
    }
    fn is_playing(&self) -> bool {
        Self::is_playing(self)
    }
    fn has_failed(&self) -> bool {
        Self::has_failed(self)
    }
    fn output_latency(&self) -> Option<Duration> {
        Self::output_latency(self)
    }
    fn sample_rate(&self) -> u32 {
        Self::sample_rate(self)
    }
}

/// The real machine: the default sound device, native dialogs and the system clock.
struct NativeHost;

impl Host for NativeHost {
    fn open_audio(&mut self, tempo: Tempo) -> Result<Box<dyn AudioOutput>, String> {
        let player = Player::new(tempo).map_err(|error| error.to_string())?;
        Ok(Box::new(player))
    }

    fn pick_file(&mut self, request: FileRequest) -> Option<PathBuf> {
        dialogs::pick(request)
    }

    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// The logo as the window and Dock icon, or `None` if the embedded PNG cannot
/// be decoded (the window then keeps the default icon).
fn window_icon() -> Option<eframe::egui::IconData> {
    eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon-256.png")).ok()
}

/// Puts the native menu bar in place and returns where its clicks arrive.
///
/// If it cannot be built the window still works through its buttons, so this
/// says why on stderr, once, and carries on.
#[cfg(target_os = "macos")]
fn install_menu(
    ctx: &eframe::egui::Context,
) -> Option<std::sync::mpsc::Receiver<menu::MenuAction>> {
    match native_menu::install(ctx) {
        Ok(events) => Some(events),
        Err(error) => {
            eprintln!("syzygy: the menu bar could not be created: {error}");
            None
        }
    }
}

/// Other systems have no native menu bar here; the buttons and keys do it all.
#[cfg(not(target_os = "macos"))]
fn install_menu(
    _ctx: &eframe::egui::Context,
) -> Option<std::sync::mpsc::Receiver<menu::MenuAction>> {
    None
}

fn main() -> eframe::Result {
    // `--autoplay` starts playback at launch, for measuring resource use.
    let autoplay = std::env::args().any(|argument| argument == "--autoplay");
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size([1000.0, 560.0])
        .with_min_inner_size([820.0, 480.0])
        .with_title("Syzygy");
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Syzygy",
        options,
        Box::new(move |creation_context| {
            theme::install(&creation_context.egui_ctx);
            let mut app = DrumApp::new(Box::new(NativeHost)).with_autoplay(autoplay);
            if let Some(events) = install_menu(&creation_context.egui_ctx) {
                app = app.with_menu_events(events);
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::window_icon;

    #[test]
    fn the_embedded_logo_decodes() {
        let icon = window_icon();
        assert_eq!(icon.map(|icon| (icon.width, icon.height)), Some((256, 256)));
    }
}
