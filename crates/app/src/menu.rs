//! What the menu bar and the top-bar buttons can ask the app to do.
//!
//! One list of actions, so a menu item, a button and a key press all take the
//! same path through [`DrumApp::perform`](crate::app::DrumApp). The native menu
//! itself lives in `native_menu.rs` and only maps its item ids to this enum.

/// Where the "Syzygy on GitHub" help item points.
pub const WEBSITE: &str = "https://github.com/EfeKiziltas/syzygy";

/// Something the user can ask for from a menu, a button or the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// "New Instrument…": add a track with an instrument of its own to change.
    NewInstrument,
    /// Play when stopped, Stop when playing.
    TogglePlay,
    /// Open the project page in the default browser.
    OpenWebsite,
    /// "Quit": close the window, after asking about unsaved changes.
    Quit,
}

impl MenuAction {
    /// Every action, in menu order.
    pub const ALL: [Self; 12] = [
        Self::Open,
        Self::Save,
        Self::SaveAs,
        Self::ExportMidi,
        Self::ExportWav,
        Self::ExportOverview,
        Self::Undo,
        Self::Redo,
        Self::NewInstrument,
        Self::TogglePlay,
        Self::OpenWebsite,
        Self::Quit,
    ];

    /// The stable id a native menu item carries for this action.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Save => "save",
            Self::SaveAs => "save-as",
            Self::ExportMidi => "export-midi",
            Self::ExportWav => "export-wav",
            Self::ExportOverview => "export-overview",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::NewInstrument => "new-instrument",
            Self::TogglePlay => "toggle-play",
            Self::OpenWebsite => "open-website",
            Self::Quit => "quit",
        }
    }

    /// The action whose [`id`](Self::id) is `id`, if any.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.id() == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_is_found_again_by_its_id() {
        for action in MenuAction::ALL {
            assert_eq!(MenuAction::from_id(action.id()), Some(action));
        }
    }

    #[test]
    fn ids_are_unique() {
        for (index, first) in MenuAction::ALL.iter().enumerate() {
            for second in MenuAction::ALL.iter().skip(index + 1) {
                assert_ne!(first.id(), second.id());
            }
        }
    }

    #[test]
    fn the_edit_menu_items_have_their_own_ids() {
        assert_eq!(MenuAction::Undo.id(), "undo");
        assert_eq!(MenuAction::Redo.id(), "redo");
    }

    #[test]
    fn an_unknown_id_is_no_action() {
        assert_eq!(MenuAction::from_id("predefined-copy"), None);
    }
}
