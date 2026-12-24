//! The parts of a track's card that can be opened and closed.

use eframe::egui;

use syzygy::model::RowId;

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

    /// Opens or closes this section of `row`.
    pub fn set_open(self, ctx: &egui::Context, row: RowId, open: bool) {
        ctx.data_mut(|data| data.insert_temp(self.id(row), open));
    }
}
