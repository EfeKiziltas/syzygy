//! The section of a track that its instrument is changed in.

use std::sync::Arc;

use eframe::egui::{self, RichText};

use super::Request;
use syzygy::instrument::MadeInstrument;
use syzygy::instrument::shelf::Shelf;
use syzygy::maker::instrument_maker;
use syzygy::model::{RowId, SoundChoice, TrackRow};

/// What names the open or closed instrument section of a row for egui.
fn maker_id(row: RowId) -> egui::Id {
    egui::Id::NULL.with(("instrument maker", row))
}

/// Whether the section that the instrument of `row` is changed in is open.
pub(super) fn is_maker_open(ctx: &egui::Context, row: RowId) -> bool {
    ctx.data(|data| data.get_temp::<bool>(maker_id(row)))
        .unwrap_or(false)
}

/// Opens or closes the section that the instrument of `row` is changed in. An
/// instrument of the kit has none.
pub fn open_maker(ctx: &egui::Context, row: RowId, open: bool) {
    ctx.data_mut(|data| data.insert_temp(maker_id(row), open));
}

/// What the user did in the section of a made instrument.
pub(super) enum MakerOutput {
    /// The instrument is like this now.
    Edit(MadeInstrument),
    /// The app has to do something.
    Ask(Request),
}

/// The section of a row that its instrument is changed in, below the controls.
pub(super) fn maker_section(
    ui: &mut egui::Ui,
    index: usize,
    row: &TrackRow,
    made: &Arc<MadeInstrument>,
    shelf: &Shelf,
) -> Option<MakerOutput> {
    let scope = format!("Track {}", index + 1);
    let id = maker_id(row.id).with("draft");
    let mut output = instrument_maker(ui, id, &scope, made).map(MakerOutput::Edit);
    if matches!(row.sound, SoundChoice::Custom(_)) {
        let note = "This track plays a WAV file. Choose “As made” as its sound to hear these.";
        ui.label(RichText::new(note).weak());
    }
    ui.horizontal_wrapped(|ui| {
        let kept = shelf.namesake(made);
        let label = if kept.is_none() {
            "Add to my instruments"
        } else {
            "Update my instruments"
        };
        let keep = ui
            .add_enabled(
                shelf.can_keep() && kept != Some(made),
                egui::Button::new(label),
            )
            .on_hover_text("Use it in other patterns too")
            .accessible_name(format!("{scope} {}", label.to_lowercase()));
        if keep.clicked() {
            output = Some(MakerOutput::Ask(Request::Keep(Arc::clone(made))));
        }
        if kept.is_some()
            && ui
                .button("Remove from my instruments")
                .on_hover_text("Patterns that use it keep it")
                .accessible_name(format!("{scope} remove from my instruments"))
                .clicked()
        {
            output = Some(MakerOutput::Ask(Request::Forget(Arc::clone(made))));
        }
        if ui
            .button("Done")
            .accessible_name(format!("{scope} done with the instrument"))
            .clicked()
        {
            open_maker(ui.ctx(), row.id, false);
        }
    });
    output
}
