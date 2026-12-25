//! What the menu bar and the top-bar buttons can ask the app to do.
//!
//! One list of actions, so a menu item, a button and a key press all take the
//! same path through [`DrumApp::perform`](crate::app::DrumApp). The native menu
//! itself lives in `native_menu.rs` and only maps its items to this enum.

use syzygy_audio::Start;

/// Where the "Syzygy on GitHub" help item points.
pub const WEBSITE: &str = "https://github.com/EfeKiziltas/syzygy";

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
    /// "Export MIDI…": write a Standard MIDI File.
    ExportMidi,
    /// "Export WAV…": write a WAV file.
    ExportWav,
    /// "Export overview…": write the overview as an SVG file.
    ExportOverview,
    /// "Undo": take back the last change to the pattern.
    Undo,
    /// "Redo": do again what Undo took back.
    Redo,
    /// "New Instrument": add a track with an instrument of its own, made from this start.
    NewInstrument(Start),
    /// Play when stopped, Stop when playing.
    TogglePlay,
    /// Open the project page in the default browser.
    OpenWebsite,
    /// "Quit": close the window, after asking about unsaved changes.
    Quit,
}
