//! A save checks as many as sixteen designs at six sample rates. Run it
//! away from the window and return the state read from disk even on refusal.

use super::Work;
use std::path::PathBuf;
use std::sync::{Arc, mpsc::Receiver};
use syzygy::background::{Job, for_window};
use syzygy::maker_footer::Choice;
use syzygy_document::instrument::{SoundChecks, kit::Kit, shelf::Shelf};

#[derive(Clone)]
pub(super) struct Files {
    pub(super) kit: Arc<Kit>,
    pub(super) shelf: Shelf,
    kit_path: PathBuf,
    checks: SoundChecks,
}

impl Files {
    pub(super) fn open(kit_path: PathBuf, shelf_path: PathBuf) -> (Self, Vec<String>) {
        let (shelf, problem) = Shelf::open_app(shelf_path);
        let mut unreadable: Vec<_> = problem.iter().map(ToString::to_string).collect();
        let kit = Arc::new(Kit::open(&kit_path).unwrap_or_else(|problem| {
            unreadable.push(problem.to_string());
            Kit::shipped().clone()
        }));
        (
            Self {
                kit,
                shelf,
                kit_path,
                checks: SoundChecks::default(),
            },
            unreadable,
        )
    }

    pub(super) fn is_saved(&self, work: &Work) -> bool {
        match work.target() {
            Some(instrument) => *self.kit.sounds(instrument) == work.made.sounds,
            None => self.shelf.own().contains(&work.made),
        }
    }
}

pub(super) enum Save {
    Kit,
    List(Choice),
}

pub(super) struct Report {
    pub(super) files: Files,
    pub(super) work: Work,
    pub(super) result: Result<String, String>,
}

impl Save {
    pub(super) fn prepare(
        self,
        ctx: &eframe::egui::Context,
        files: &Files,
        work: &Work,
    ) -> (Job, Receiver<Report>) {
        let mut files = files.clone();
        let mut work = work.clone();
        for_window(ctx, move || {
            let result = self.write(&mut files, &mut work);
            Report {
                files,
                work,
                result,
            }
        })
    }

    fn write(self, files: &mut Files, work: &mut Work) -> Result<String, String> {
        let said = match self {
            Self::Kit => {
                work.save(&mut files.kit, &files.kit_path, &mut files.checks)?;
                format!("{} is saved in the kit", work.made.name)
            }
            Self::List(choice) => {
                let (made, said) = choice
                    .carry_out(&mut files.shelf, &work.made)
                    .map_err(|error| error.to_string())?;
                work.made = made;
                said
            }
        };
        Ok(format!("{said}. Rebuild Syzygy to use these changes."))
    }
}
