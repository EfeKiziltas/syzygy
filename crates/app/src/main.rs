//! The Syzygy desktop application.
//!
//! This file only opens the real window and connects the real sound output
//! and file dialogs to it, so it is left out of the coverage measurement (see
//! `COVERAGE.md`). Everything it connects is tested through fakes.

mod app;
mod audio_link;
mod dialogs;
mod host;
mod menu;
#[cfg(target_os = "macos")]
mod native_menu;
mod reorder;
mod ui;

#[cfg(test)]
mod fake;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use app::DrumApp;
use eframe::egui;
use host::{AudioOutput, FileRequest, Host, Suggestion};
use syzygy_audio::{Arrangement, Metronome, StripSettings, Transport};
use syzygy_engine::{Step, Tempo};
use syzygy_player::{AudioError, Notifier, Player};

use syzygy::theme;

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
    fn strike(&mut self, track: usize, step: Step) -> Result<(), AudioError> {
        Self::strike(self, track, step)
    }
    fn set_metronome(&mut self, metronome: Option<Metronome>) -> Result<(), AudioError> {
        Self::set_metronome(self, metronome)
    }
    fn click(&mut self) -> Result<(), AudioError> {
        Self::click(self)
    }
    fn position_beats(&self) -> f64 {
        Self::position_beats(self)
    }
    fn start_beats(&self) -> f64 {
        Self::start_beats(self)
    }
    fn track_position_beats(&self, track: usize) -> f64 {
        Self::track_position_beats(self, track)
    }
    fn buffer_duration(&self) -> Option<Duration> {
        Self::buffer_duration(self)
    }
    fn transport(&self) -> Transport {
        Self::transport(self)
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

/// The real machine: the default sound device, native dialogs, the system
/// clock and threads.
struct NativeHost {
    /// The window, which a sound device that stops working wakes up: an idle
    /// window would not notice the loss until something else made it draw.
    ctx: eframe::egui::Context,
}

impl Host for NativeHost {
    fn open_audio(&mut self, tempo: Tempo) -> Result<Box<dyn AudioOutput>, String> {
        let ctx = self.ctx.clone();
        let wake: Notifier = Arc::new(move || ctx.request_repaint());
        let player = Player::with_notifier(tempo, wake).map_err(|error| error.to_string())?;
        Ok(Box::new(player))
    }

    fn pick_file(&mut self, request: FileRequest, suggestion: &Suggestion) -> Option<PathBuf> {
        dialogs::pick(request, suggestion)
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn data_folder(&self) -> Option<PathBuf> {
        host::data_folder(
            std::env::var_os("HOME"),
            std::env::var_os("XDG_DATA_HOME"),
            cfg!(target_os = "macos"),
        )
    }

    fn spawn(&mut self, job: syzygy::background::Job) {
        syzygy::background::spawn(job);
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

/// All four starter tracks and the Add track button fit at this size in points.
const OPENING_SIZE: egui::Vec2 = egui::vec2(1000.0, 736.0);
const MIN_SIZE: egui::Vec2 = egui::vec2(820.0, 480.0);

/// `AppKit` excludes the menu bar and Dock. Subtract the standard window frame
/// as well, since egui asks for the size inside the title bar.
#[cfg(target_os = "macos")]
#[expect(
    clippy::cast_possible_truncation,
    reason = "egui uses f32 for screen points"
)]
fn available_content_size() -> Option<egui::Vec2> {
    use objc2_app_kit::{NSScreen, NSWindow, NSWindowStyleMask as Style};

    let main = objc2::MainThreadMarker::new()?;
    let screen = NSScreen::mainScreen(main)?;
    let style = Style::Titled | Style::Closable | Style::Miniaturizable | Style::Resizable;
    let content = NSWindow::contentRectForFrameRect_styleMask(screen.visibleFrame(), style, main);
    let size = egui::vec2(content.size.width as f32, content.size.height as f32);
    (size.x > 0.0 && size.y > 0.0).then_some(size)
}

/// eframe has already limited the opening size to the monitor. A smaller
/// work area can reduce it further. Keep the window resizable afterwards.
fn fit_window(
    viewport: egui::ViewportBuilder,
    available: Option<egui::Vec2>,
) -> egui::ViewportBuilder {
    let requested = viewport.inner_size.unwrap_or(OPENING_SIZE);
    let size = available.map_or(requested, |area| requested.min(area));
    viewport
        .with_inner_size(size)
        .with_min_inner_size(MIN_SIZE.min(size))
}

fn main() -> eframe::Result {
    // `--autoplay` starts playback at launch, for measuring resource use.
    let autoplay = std::env::args().any(|argument| argument == "--autoplay");
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(OPENING_SIZE)
        .with_clamp_size_to_monitor_size(true)
        .with_title("Syzygy");
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        window_builder: Some(Box::new(|viewport| {
            #[cfg(target_os = "macos")]
            let available = available_content_size();
            #[cfg(not(target_os = "macos"))]
            let available = None;
            fit_window(viewport, available)
        })),
        ..Default::default()
    };
    eframe::run_native(
        "Syzygy",
        options,
        Box::new(move |creation_context| {
            theme::install(&creation_context.egui_ctx);
            let mut app = DrumApp::new(Box::new(NativeHost {
                ctx: creation_context.egui_ctx.clone(),
            }))
            .with_autoplay(autoplay);
            if let Some(events) = install_menu(&creation_context.egui_ctx) {
                app = app.with_menu_events(events);
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::{MIN_SIZE, OPENING_SIZE, egui, fit_window, window_icon};

    #[test]
    fn a_large_screen_leaves_the_opening_size_and_resize_limits_alone() {
        let window = fit_window(
            egui::ViewportBuilder::default(),
            Some(egui::vec2(1440.0, 900.0)),
        );
        assert_eq!(window.inner_size, Some(egui::vec2(1000.0, 736.0)));
        assert_eq!(window.min_inner_size, Some(egui::vec2(820.0, 480.0)));
        assert_eq!(window.max_inner_size, None);
    }

    #[test]
    fn the_work_area_can_shorten_the_window_without_widening_it() {
        let window = egui::ViewportBuilder::default().with_inner_size([940.0, OPENING_SIZE.y]);
        let fitted = fit_window(window, Some(egui::vec2(1280.0, 654.0)));
        assert_eq!(fitted.inner_size, Some(egui::vec2(940.0, 654.0)));
        assert_eq!(fitted.min_inner_size, Some(MIN_SIZE));
    }

    #[test]
    fn the_minimum_cannot_undo_the_monitor_limit() {
        let small = egui::vec2(800.0, 450.0);
        let window = fit_window(
            egui::ViewportBuilder::default().with_inner_size(small),
            None,
        );
        assert_eq!(window.inner_size, Some(small));
        assert_eq!(window.min_inner_size, Some(small));
    }

    #[test]
    fn the_embedded_logo_decodes() {
        let icon = window_icon();
        assert_eq!(icon.map(|icon| (icon.width, icon.height)), Some((256, 256)));
    }
}
