//! Which pattern counts as saved and where Save writes.
//!
//! A resumed draft still needs a filename, even when its playable cells
//! are already in the last session. Keep the decision to prompt on Quit
//! separate from the decision to write a system recovery copy.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use crate::files::display_name;
use crate::model::Model;

use crate::storage;

/// Where the pattern was last safe: what "edited" is measured against, and
/// where Save writes.
#[derive(Debug)]
pub enum SavePoint {
    /// Never saved or opened: an untitled pattern, as it was at the start.
    Untitled(Model),
    /// In a file.
    File {
        /// Which file.
        path: PathBuf,
        /// The pattern the file holds.
        holds: Model,
    },
    /// The exact draft already in last-session.json, including unfinished text.
    Resumed(Model),
    /// Restored from the recovery copy, which stays until this is somewhere else.
    Recovered,
}

/// What the window starts with.
pub struct Opening {
    /// The pattern to show.
    pub model: Model,
    /// Where it was last safe.
    pub save_point: SavePoint,
    /// Why it is not the file that was open last, if it should have been.
    pub warning: Option<String>,
}

impl Opening {
    /// A named file may have changed since Quit. Prefer its current contents.
    /// If it cannot be loaded, the snapshot stays available as an untitled draft.
    #[must_use]
    pub fn from_session(snapshot: Option<storage::session::Snapshot>) -> Self {
        let Some(snapshot) = snapshot else {
            let model = Model::default();
            return Self {
                save_point: SavePoint::Untitled(model.clone()),
                model,
                warning: None,
            };
        };
        let mut warning = None;
        if let Some(path) = snapshot.file {
            match storage::load(&path) {
                Ok(model) => {
                    return Self {
                        save_point: SavePoint::in_file(path, &model),
                        model,
                        warning,
                    };
                }
                Err(error) => {
                    let name = display_name(&path);
                    warning = Some(format!(
                        "Could not open {name} again: {error}. This is the pattern as it was last saved, without a file."
                    ));
                }
            }
        }
        let model = snapshot.model;
        Self {
            save_point: SavePoint::Resumed(model.clone()),
            model,
            warning,
        }
    }
}

impl SavePoint {
    /// The file contains the playable cells, even if typing is unfinished.
    #[must_use]
    pub fn in_file(path: PathBuf, model: &Model) -> Self {
        Self::File {
            path,
            holds: model.playable().into_owned(),
        }
    }

    /// The file the pattern is in, if it is in one.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::File { path, .. } => Some(path),
            Self::Untitled(_) | Self::Resumed(_) | Self::Recovered => None,
        }
    }

    /// A draft is unsaved until the user gives it a file.
    #[must_use]
    pub fn is_edited(&self, model: &Model) -> bool {
        match self {
            Self::Untitled(holds) | Self::File { holds, .. } => holds != model,
            Self::Resumed(_) | Self::Recovered => true,
        }
    }

    /// Quit leaves a resumed draft intact. Open can replace it, so it still
    /// asks about any unsaved document, even an unchanged draft.
    #[must_use]
    pub fn has_new_edits(&self, model: &Model) -> bool {
        match self {
            Self::Resumed(draft) => draft != model,
            _ => self.is_edited(model),
        }
    }

    /// The pattern that a recovery copy has to hold, if one is needed: only
    /// playable changes that are not already on disk.
    #[must_use]
    pub fn to_recover<'a>(&self, model: &'a Model) -> Option<Cow<'a, Model>> {
        // Normalising unfinished text would otherwise copy both identical
        // drafts on every frame until the user edits one.
        if matches!(self, Self::Resumed(draft) if draft == model) {
            return None;
        }
        let playable = model.playable();
        let needed = match self {
            Self::Resumed(draft) => draft.playable() != playable,
            _ => self.is_edited(&playable),
        };
        needed.then_some(playable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfinished_text_is_an_edit_but_the_playable_cell_is_already_saved() {
        let mut model = crate::fixtures::four_tracks();
        let starter = SavePoint::Untitled(model.clone());
        model.set_notation(0, "Xx?");
        let file = SavePoint::in_file(PathBuf::from("practice.json"), &model);

        for point in [&starter, &file] {
            assert!(point.is_edited(&model));
            assert!(point.to_recover(&model).is_none());
        }

        model.set_notation(0, "Xxx");
        assert!(file.to_recover(&model).is_some());
    }

    #[test]
    fn only_the_resumed_draft_still_has_a_copy_on_disk() {
        let mut model = crate::fixtures::four_tracks();
        let resumed = SavePoint::Resumed(model.playable().into_owned());
        let recovered = SavePoint::Recovered;

        for point in [&resumed, &recovered] {
            assert!(point.is_edited(&model));
            assert!(point.path().is_none());
        }
        assert!(resumed.to_recover(&model).is_none());
        assert!(recovered.to_recover(&model).is_some());
        assert!(!resumed.has_new_edits(&model));
        assert!(recovered.has_new_edits(&model));

        model.cycle_step(1, 0);
        assert!(resumed.has_new_edits(&model));
        assert!(resumed.to_recover(&model).is_some());
    }
}
