//! The parts of a track's card that can be opened and closed.

use eframe::egui;

use syzygy::focus::Reminder;
use syzygy_document::model::RowId;

/// A part of a track's card that is closed until the user opens it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    /// The track's equalizer.
    Equalizer,
    /// Where the track's instrument is changed. An instrument of the kit has none.
    Instrument,
}

impl Section {
    /// What names this section of `row` for egui.
    pub(super) fn id(self, row: RowId) -> egui::Id {
        egui::Id::NULL.with(("section", self, row))
    }

    /// Whether this section of `row` is open.
    pub(super) fn is_open(self, ctx: &egui::Context, row: RowId) -> bool {
        ctx.data(|data| data.get_temp(self.id(row)))
            .unwrap_or(false)
    }

    /// Opens this section of `row` and has the whole card shown, as it may be
    /// outside of the window. For when the card has been drawn as it was.
    pub fn reveal(self, ctx: &egui::Context, row: RowId) {
        self.set_open(ctx, row, true);
        self.to_be_shown(row).leave(ctx);
    }

    /// Whether the card has to be shown now, which is said once.
    pub(super) fn take_reveal(self, ctx: &egui::Context, row: RowId) -> bool {
        self.to_be_shown(row).take(ctx)
    }

    /// That the card is to be shown.
    fn to_be_shown(self, row: RowId) -> Reminder {
        Reminder::new(self.id(row), "show the card")
    }

    /// Opens or closes this section of `row`.
    pub fn set_open(self, ctx: &egui::Context, row: RowId, open: bool) {
        ctx.data_mut(|data| data.insert_temp(self.id(row), open));
    }
}
