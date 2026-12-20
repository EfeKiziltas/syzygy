//! The drumapp desktop application.

mod app;
mod storage;
mod theme;
mod ui;

use app::DrumApp;
use drumapp::model::Model;
use drumapp_audio::Player;
use drumapp_engine::Tempo;

/// Opens the sound output at `bpm`, describing any failure as text for the UI.
fn open_player(bpm: u16) -> Result<Player, String> {
    let tempo = Tempo::new(bpm).map_err(|error| error.to_string())?;
    Player::new(tempo).map_err(|error| error.to_string())
}

fn main() -> eframe::Result {
    let (player, audio_error) = match open_player(Model::default().bpm) {
        Ok(player) => (Some(player), None),
        Err(error) => (None, Some(error)),
    };
    // `--autoplay` starts playback at launch, for measuring resource use.
    let autoplay = std::env::args().any(|argument| argument == "--autoplay");
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 560.0])
            .with_min_inner_size([820.0, 480.0])
            .with_title("drumapp"),
        ..Default::default()
    };
    eframe::run_native(
        "drumapp",
        options,
        Box::new(move |creation_context| {
            theme::install(&creation_context.egui_ctx);
            Ok(Box::new(
                DrumApp::new(player, audio_error).with_autoplay(autoplay),
            ))
        }),
    )
}
