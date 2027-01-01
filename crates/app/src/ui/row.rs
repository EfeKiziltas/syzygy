//! One track of the list: its card, with the controls, the sections and the steps.

use eframe::egui::{self, Align, Color32, Layout, Rect, TextEdit, TextStyle, Theme};
use syzygy_engine::{Step, Swing, Tempo};

use super::handle::{Grip, grab_of, grip_handle, is_held};
use super::maker_section::{MakerOutput, closes_panel, maker_section};
use super::pickers::{
    Choices, SoundPick, instrument_picker, length_buttons, limb_picker, own_tempo_controls,
    sound_picker, step_picker,
};
use super::row_edit::RowEdit;
use super::row_tools::{ROW_TOOLS_WIDTH, row_tools};
use super::steps::step_grid;
use super::strip::equalizer;
use super::{Request, Section, control_name, glass_card, track_name};
use crate::reorder::Extent;
use syzygy::theme;
use syzygy::widgets::{instrument_dot, problem_line, style_sliders};
use syzygy_document::model::{RowId, TrackRow};

/// How strongly the card of a track that is being dragged is drawn.
const DRAGGED_OPACITY: f32 = 0.45;

/// What a row is told that is not in the row itself.
#[derive(Clone, Copy)]
pub(super) struct RowContext<'a> {
    /// Its place in the list, from the top.
    pub(super) index: usize,
    /// How many rows there are.
    pub(super) count: usize,
    /// Whether the track is heard, by its mute and the solos.
    pub(super) audible: bool,
    /// The step that is playing, while playing.
    pub(super) playhead: Option<usize>,
    /// The tempo of a track that has none of its own.
    pub(super) master_bpm: Tempo,
    /// The feel inherited by tracks set to Follow pattern.
    pub(super) pattern_swing: Swing,
    /// The instruments to choose from besides the kit.
    pub(super) choices: &'a Choices<'a>,
}

/// What a row says after one frame.
pub(super) struct RowOutput {
    /// Where the card of the row is on screen.
    pub(super) card: Extent,
    /// How far the hold of the card is below the pointer where the handle
    /// was grabbed; zero when it is not held.
    pub(super) grab: f32,
    /// What the list is to be scrolled to for this row, if anything.
    pub(super) shown: Option<Rect>,
    /// What was done in the card.
    pub(super) done: CardOutput,
}

/// What the user did in a card in one frame.
pub(super) struct CardOutput {
    /// What is being done with the row's handle.
    pub(super) grip: Grip,
    /// The changes for the model, in the order they were made.
    pub(super) edits: Vec<RowEdit>,
    /// What this row asks the app for, if anything.
    pub(super) request: Option<Request>,
    /// The track is to be heard once.
    pub(super) listen: bool,
    /// The instrument panel is to open or close.
    toggle_panel: bool,
    /// Where the handle is, if it is to be shown.
    handle_shown: Option<Rect>,
    /// The whole card is to be shown.
    reveal: bool,
}

/// Draws one track. Instrument and step-duration choices change the row directly.
///
/// Everything in the row is named for the row, not for its place, so that
/// what egui keeps for a widget (the cursor and undo history of the notation
/// field, say) stays with its track when the track moves. While the row's
/// handle is being dragged the whole card is drawn faintly.
pub(super) fn row_ui(ui: &mut egui::Ui, context: RowContext<'_>, row: &mut TrackRow) -> RowOutput {
    let theme = theme::theme_of(ui);
    let id = syzygy::focus::editor_id(ui, egui::Id::NULL.with(("row", row.id)));
    let builder = egui::UiBuilder::new().scope_id(id);
    let card = ui.scope_builder(builder, |ui| {
        if is_held(ui.ctx(), row.id) {
            ui.multiply_opacity(DRAGGED_OPACITY);
        }
        glass_card(ui, theme, |ui| card_contents(ui, theme, context, row))
    });
    let done = card.inner;
    let rect = card.response.rect;
    let card = Extent {
        top: rect.top(),
        bottom: rect.bottom(),
    };
    RowOutput {
        card,
        grab: grab_of(ui, row.id, done.grip, card),
        shown: done.reveal.then_some(rect).or(done.handle_shown),
        done,
    }
}

/// Draws what is in a card, from the top.
fn card_contents(
    ui: &mut egui::Ui,
    theme: Theme,
    context: RowContext<'_>,
    row: &mut TrackRow,
) -> CardOutput {
    let RowContext { index, .. } = context;
    // The colour of the instrument as the frame began.
    let accent = theme::instrument_accent(&row.instrument, theme);
    ui.spacing_mut().item_spacing.y = theme::GRID;
    let mut done = top_line(ui, theme, context, row, accent);
    equalizer_section(ui, theme, index, row, accent);
    if let Some((panel, reveal)) = instrument_section(ui, context, row) {
        done.listen = panel.listen;
        done.edits.extend(panel.edits);
        done.request = panel.request.or(done.request);
        done.reveal = reveal;
    }
    // Only now: a panel that closes is drawn once more, so that what was
    // last done in it counts.
    if done.toggle_panel {
        toggle_instrument_panel(ui.ctx(), row.id);
    }
    problem_line(ui, row.notation_error.as_ref());
    done.edits.extend(step_grid(
        ui,
        index,
        row,
        context.master_bpm,
        context.playhead,
    ));
    done
}

/// The controls at the left of a card and the tools at its right.
///
/// The tools sit in a fixed place at the card's right edge, found from the edge
/// and not from where the controls on the left ended, so they line up from row
/// to row however the controls wrap. The controls wrap in the room that is
/// left, with a gap before the volume slider.
fn top_line(
    ui: &mut egui::Ui,
    theme: Theme,
    context: RowContext<'_>,
    row: &mut TrackRow,
    accent: Color32,
) -> CardOutput {
    ui.horizontal_top(|ui| {
        let line = ui.available_rect_before_wrap();
        let controls_width = (line.width() - ROW_TOOLS_WIDTH - theme::GRID).max(0.0);
        let mut done = ui
            .allocate_ui_with_layout(
                egui::vec2(controls_width, 0.0),
                Layout::left_to_right(Align::Center).with_main_wrap(true),
                |ui| row_controls(ui, theme, context, row, line.right()),
            )
            .inner;
        if row_tools(ui, line, context.index, row, accent) {
            done.edits.push(RowEdit::Remove);
        }
        done
    })
    .inner
}

/// The equalizer of a row, if it is open.
fn equalizer_section(
    ui: &mut egui::Ui,
    theme: Theme,
    index: usize,
    row: &mut TrackRow,
    accent: Color32,
) {
    if !Section::Equalizer.is_open(ui.ctx(), row.id) {
        // What comes below stays the same control for egui, so that a number
        // that is typed there counts when the button closes this.
        ui.skip_ahead_auto_ids(1);
        return;
    }
    ui.horizontal_wrapped(|ui| {
        style_sliders(ui, theme, Some(accent));
        equalizer(ui, &mut row.strip, &track_name(index));
    });
}

/// The instrument panel of a row, if it has a made instrument and the panel is
/// open. Also says whether the card is to be shown.
fn instrument_section(
    ui: &mut egui::Ui,
    context: RowContext<'_>,
    row: &TrackRow,
) -> Option<(MakerOutput, bool)> {
    let made = row.instrument.made()?;
    if !Section::Instrument.is_open(ui.ctx(), row.id) {
        return None;
    }
    let RowContext {
        index,
        choices,
        audible,
        ..
    } = context;
    let output = maker_section(ui, index, row, made, choices, audible);
    Some((output, Section::Instrument.take_reveal(ui.ctx(), row.id)))
}

/// Opens the instrument panel of `row`, or closes it.
fn toggle_instrument_panel(ctx: &egui::Context, row: RowId) {
    if Section::Instrument.is_open(ctx, row) {
        Section::Instrument.set_open(ctx, row, false);
        // The card was drawn as it was.
        ctx.request_repaint();
    } else {
        Section::Instrument.reveal(ctx, row);
    }
}

/// The controls of a row from its handle to its last button, in the order
/// they are drawn.
fn row_controls(
    ui: &mut egui::Ui,
    theme: Theme,
    context: RowContext<'_>,
    row: &mut TrackRow,
    right: f32,
) -> CardOutput {
    let RowContext { index, .. } = context;
    let handle = grip_handle(ui, theme, index, context.count, row.id);
    let mut done = CardOutput {
        grip: handle.grip,
        edits: handle.key_move.map(RowEdit::MoveTo).into_iter().collect(),
        request: None,
        listen: false,
        toggle_panel: false,
        handle_shown: handle.shown,
        reveal: false,
    };
    instrument_dot(ui, theme, &row.instrument);
    if instrument_picker(ui, index, row, context.choices) {
        done.edits.push(RowEdit::MakeInstrument);
    }
    match sound_picker(ui, index, row) {
        Some(SoundPick::Choose(sound)) => done.edits.push(RowEdit::SetSound(sound)),
        Some(SoundPick::LoadFile) => {
            done.request = Some(Request::LoadSound(super::SoundTarget::of(row)));
        }
        None => {}
    }
    limb_picker(ui, index, row);
    step_picker(ui, index, row);
    let edits = &mut done.edits;
    edits.extend(own_tempo_controls(
        ui,
        index,
        row.own_bpm,
        context.master_bpm,
    ));
    // Only the first line shares its space with the mixer. Once the
    // controls wrap, use the whole card so the grid stays in view.
    if ui.cursor().top() >= ui.max_rect().top() + theme::CONTROL_HEIGHT {
        ui.expand_to_include_x(right);
    }
    super::swing::track_swing(ui, index, &mut row.swing);
    if row.swing.unwrap_or(context.pattern_swing) != Swing::Straight
        && row.timing(context.pattern_swing).swing() == Swing::Straight
    {
        ui.add(egui::Label::new("Straight on this grid").extend())
            .on_hover_text(
                "Your swing setting stays selected. It will apply on a compatible grid.",
            );
    } else {
        // Keep length buttons on their screen-reader targets when the hint changes.
        ui.skip_ahead_auto_ids(1);
    }
    edits.extend(length_buttons(ui, index, row.cell.len().get()).map(RowEdit::SetLength));
    edits.extend(notation_field(ui, index, row).map(RowEdit::SetNotation));
    if row.instrument.made().is_some() {
        done.toggle_panel = panel_button(ui, index, row.id);
    }
    done
}

/// The button that shows whether the instrument panel is open. Returns whether
/// it is to open or close.
fn panel_button(ui: &mut egui::Ui, index: usize, row: RowId) -> bool {
    let open = Section::Instrument.is_open(ui.ctx(), row);
    let button = egui::Button::selectable(open, "Edit instrument")
        .frame_when_inactive(true)
        .wrap_mode(egui::TextWrapMode::Extend);
    let button = ui
        .add(button)
        .accessible_name(control_name(index, "edit the instrument"));
    closes_panel(&button)
}

/// The notation text field. Says the new text if it was edited.
///
/// Its id is the row's, so the cursor and the undo history stay with the track.
fn notation_field(ui: &mut egui::Ui, index: usize, row: &TrackRow) -> Option<String> {
    let mut draft = row.notation.clone();
    let response = ui.add(
        TextEdit::singleline(&mut draft)
            .id(syzygy::focus::editor_id(
                ui,
                egui::Id::NULL.with(("notation", row.id)),
            ))
            .interactive(ui.is_enabled())
            .font(TextStyle::Monospace)
            .desired_width(128.0),
    );
    let changed = response.changed();
    // Leave the line below the field clear for a notation error.
    let mut key = egui::Tooltip::for_enabled(&response);
    key.popup = key.popup.align(egui::RectAlign::TOP_START);
    key.show(|ui| {
        ui.label(Step::notation_key());
    });
    response.accessible_name(control_name(index, "notation"));
    changed.then_some(draft)
}
