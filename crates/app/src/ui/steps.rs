//! The step squares of a track.

use eframe::egui::{self, Align2, FontId, Role, ScrollArea, Sense, StrokeKind, WidgetInfo};
use syzygy_engine::{Step, StepDuration, Tempo};

use super::row_edit::RowEdit;
use syzygy::theme;
use syzygy::widgets::paint_focus;
use syzygy_document::colours::Paint;
use syzygy_document::model::{TrackRow, step_beats};

/// Width of one beat on screen. Step squares are sized from this, so tracks line up in time.
const PIXELS_PER_BEAT: f32 = 96.0;
/// Height of a step square.
const STEP_HEIGHT: f32 = 28.0;
/// Steps narrower than this do not get their symbol drawn.
const MIN_WIDTH_FOR_SYMBOL: f32 = 16.0;
/// Space around a step square so neighbours do not touch.
const STEP_GAP: f32 = 2.0;

pub(super) fn step_grid(
    ui: &mut egui::Ui,
    index: usize,
    row: &TrackRow,
    master_bpm: Tempo,
    playhead: Option<usize>,
) -> Option<RowEdit> {
    let mut edit = None;
    let width = step_width(row.effective_step(master_bpm));
    ScrollArea::horizontal()
        .id_salt(("grid", row.id))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (step_index, step) in row.cell.steps().iter().enumerate() {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(width, STEP_HEIGHT), Sense::click());
                    let label = || {
                        format!(
                            "Track {} step {}: {}",
                            index + 1,
                            step_index + 1,
                            step_name(*step)
                        )
                    };
                    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label()));
                    if response.clicked() {
                        edit = Some(RowEdit::CycleStep(step_index));
                    }
                    if response.secondary_clicked() {
                        edit = Some(RowEdit::ClearStep(step_index));
                    }
                    // A long cell is wider than the window.
                    if response.gained_focus() {
                        response.scroll_to_me(None);
                    }
                    let is_playhead = playhead == Some(step_index);
                    // Keep the focus target above even when clipped. The playhead's
                    // glow can reach into view from outside the scroll area.
                    if !is_playhead && !ui.is_rect_visible(rect) {
                        continue;
                    }
                    // Even the fastest independent parts need two points of ink.
                    let gap = STEP_GAP.min((rect.width() - 2.0) * 0.5);
                    let tile = rect.shrink2(egui::vec2(gap, STEP_GAP));
                    paint_step(
                        ui,
                        &response,
                        tile,
                        *step,
                        (&row.instrument).into(),
                        is_playhead,
                    );
                    if response.hovered() {
                        response.on_hover_ui(|ui| {
                            ui.label(format!(
                                "{}\nClick to cycle the stroke. Right-click for a rest.",
                                label()
                            ));
                        });
                    }
                }
            });
        });
    edit
}

/// Draws one step tile: a rounded square in the instrument's colour, its symbol
/// in the middle and, for the step being played, a bright ring with a glow.
fn paint_step(
    ui: &egui::Ui,
    response: &egui::Response,
    rect: egui::Rect,
    step: Step,
    paint: Paint,
    is_playhead: bool,
) {
    let theme = theme::theme_of(ui);
    let look = theme::step_look(theme, paint, step);
    let painter = ui.painter();
    // Without a symbol, a lit rest can look just like a ghost. Use the
    // gaps for the markers and keep the height of the stroke visible.
    if rect.width() < MIN_WIDTH_FOR_SYMBOL {
        // A short dash keeps a rest distinct from even the quietest stroke.
        let (ink, colour) = if step.is_sounding() {
            (rect, look.fill)
        } else {
            let dash = rect.shrink2(egui::vec2(0.0, rect.height() * 0.375));
            (dash, look.outline.color)
        };
        painter.rect_filled(ink, ink.width() * 0.25, colour);
        if is_playhead {
            let ring = theme::playhead_ring(theme);
            if step.is_sounding() && ink.width() > 2.0 * ring.width {
                painter.rect_stroke(ink, ink.width() * 0.25, ring, StrokeKind::Outside);
            } else {
                painter.rect_filled(response.rect.with_max_y(rect.top()), 0.0, ring.color);
            }
        }
        if response.has_focus() {
            painter.rect_filled(
                response.rect.with_min_y(rect.bottom()),
                0.0,
                ui.visuals().selection.stroke.color,
            );
        }
        return;
    }
    let radius = f32::from(theme::TILE_RADIUS);
    let mut fill = look.fill;
    if is_playhead {
        painter.add(theme::playhead_glow(theme, paint).as_shape(rect, radius));
        if !step.is_sounding() {
            // A rest under the playhead lights up faintly, so the ring has something to hold.
            fill = theme::instrument_accent(paint, theme).gamma_multiply(0.3);
        }
    }
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(rect, radius, look.outline, StrokeKind::Inside);
    if step.is_sounding() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            step.symbol(),
            FontId::monospace(14.0),
            look.symbol,
        );
    }
    if is_playhead {
        painter.rect_stroke(
            rect,
            radius + 1.0,
            theme::playhead_ring(theme),
            StrokeKind::Outside,
        );
    }
    paint_focus(ui, response, rect, radius);
}

/// The step square width in pixels: proportional to how long the step lasts in master beats.
fn step_width(step: StepDuration) -> f32 {
    // Step lengths are between 1/32 and 32 beats; narrower or wider than
    // this is clamped so a square never vanishes or fills the screen.
    let beats = step_beats(step).clamp(1.0 / 32.0, 32.0);
    PIXELS_PER_BEAT * to_f32(beats)
}

/// Converts a small positive number to `f32` for drawing.
// Pixel maths: the value is between 1/32 and 32, well within `f32` precision.
#[expect(clippy::cast_possible_truncation)]
const fn to_f32(value: f64) -> f32 {
    value as f32
}

/// A step's strength in words, for screen readers and tests.
const fn step_name(step: Step) -> &'static str {
    match step {
        Step::Rest => "rest",
        Step::Ghost => "ghost",
        Step::Stroke => "stroke",
        Step::Accent => "accent",
    }
}
