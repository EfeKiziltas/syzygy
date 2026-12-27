//! A button acts on the version the player saw. Text and knob focus stay
//! with a sound slot across edits, even when Undo restores an earlier version.

use std::sync::{Arc, Weak};

use eframe::egui;
use syzygy_document::instrument::{MadeInstrument, SoundId};

/// Shared by every panel showing the same draft.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub struct DraftId(egui::Id);

struct Shown {
    // Prevent address reuse without retaining the instrument or its sounds.
    made: Weak<MadeInstrument>,
    id: DraftId,
    finishing: bool,
}

// egui evicts an entry as soon as a pass ends without republishing it.
type VisibleDrafts = egui::cache::FramePublisher<SoundId, Shown>;

impl DraftId {
    /// The version of an instrument on screen, also used in the track menus.
    #[must_use]
    pub fn of(ctx: &egui::Context, made: &Arc<MadeInstrument>) -> Self {
        let slot = made.sounds.id(0);
        let pass = ctx.cumulative_pass_nr();
        let held = ctx.input(|i| i.pointer.primary_down());
        ctx.memory_mut(|memory| {
            let drafts = memory.caches.cache::<VisibleDrafts>();
            let shown = drafts
                .get(&slot)
                .filter(|shown| shown.made.as_ptr() == Arc::as_ptr(made));
            let (id, finishing) = match shown {
                Some(shown) => (shown.id, shown.finishing),
                None => (Self(egui::Id::NULL.with((slot, pass))), false),
            };
            // Only the click committing the edit gets the old button.
            if !finishing || held {
                drafts.set(
                    slot,
                    Shown {
                        made: Arc::downgrade(made),
                        id,
                        finishing,
                    },
                );
            }
            id
        })
    }

    /// The mouse-down that commits a knob and a click waiting on the last
    /// letter of a name both belong to the finished edit, even on a shared track.
    pub fn finish_press(ctx: &egui::Context, finished: &Arc<MadeInstrument>) {
        if ctx.input(|i| i.pointer.primary_pressed() && i.pointer.primary_down())
            || crate::focus::press_waiting(ctx)
        {
            let slot = finished.sounds.id(0);
            ctx.memory_mut(|memory| {
                let drafts = memory.caches.cache::<VisibleDrafts>();
                if let Some(shown) = drafts.get(&slot) {
                    drafts.set(
                        slot,
                        Shown {
                            made: Arc::downgrade(finished),
                            id: shown.id,
                            finishing: true,
                        },
                    );
                }
            });
        }
    }
}
