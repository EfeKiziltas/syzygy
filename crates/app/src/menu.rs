//! What the menu bar and the top-bar buttons can ask the app to do.
//!
//! One list of actions, so a menu item, a button and a key press all take the
//! same path through [`DrumApp::perform`](crate::app::DrumApp). The native menu
//! itself lives in `native_menu.rs` and only maps its items to this enum.

use syzygy_document::instrument::kit::Preset;

/// Where the "Syzygy on GitHub" help item points.
pub const WEBSITE: &str = "https://github.com/EfeKiziltas/syzygy";

/// What to write when exporting the pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Export {
    /// A Standard MIDI File.
    Midi,
    /// The sound as a WAV file.
    Wav,
    /// The overview as an SVG file.
    Overview,
}

impl Export {
    /// File menu and top bar, in the same order.
    pub const ALL: [Self; 3] = syzygy_engine::all_variants!(Export: Midi, Wav, Overview);

    /// The button in the window.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Midi => "Export MIDI…",
            Self::Wav => "Export WAV…",
            Self::Overview => "Export overview…",
        }
    }
}

/// Something the user can ask for from a menu, a button or the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "some of them are only in the menu bar of the Mac")
)]
pub enum MenuAction {
    /// "Open…": load a pattern file.
    Open,
    /// "Save": write the pattern to the file it came from or was saved to.
    Save,
    /// "Save As…": write the pattern to a file.
    SaveAs,
    /// Write the pattern in another format.
    Export(Export),
    /// "Undo": take back the last change to the pattern.
    Undo,
    /// "Redo": do again what Undo took back.
    Redo,
    /// "New Instrument": add a track with an instrument of its own, made from this start.
    NewInstrument(Preset),
    /// Play when stopped, Stop when playing.
    TogglePlay,
    /// Open the project page in the default browser.
    OpenWebsite,
    /// "Quit": close the window, after asking about unsaved changes.
    Quit,
}

impl MenuAction {
    /// What can still run without changing the subject of an open question.
    pub const fn allowed_during_question(self) -> bool {
        match self {
            Self::OpenWebsite | Self::Quit => true,
            Self::Open
            | Self::Save
            | Self::SaveAs
            | Self::Export(_)
            | Self::Undo
            | Self::Redo
            | Self::NewInstrument(_)
            | Self::TogglePlay => false,
        }
    }
}
