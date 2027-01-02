//! The panel with the overview of the pattern.

use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, StrokeKind};
use syzygy::focus::Reminder;
use syzygy_engine::Instrument;
use syzygy_export::{Piece, Role as Mark, Sheet, look};

use super::glass_card;
use syzygy::theme;
use syzygy::widgets::paint_focus;
use syzygy_document::colours::Paint;
use syzygy_document::model::{Model, OverviewCache, OverviewState, Position};

fn reveal() -> Reminder {
    Reminder::new(egui::Id::NULL, "show the overview")
}

/// Use the normal text colour for contrast on both cards. The underline
/// stays visible before the pointer or keyboard reaches the link.
pub(super) fn realignment_link(ui: &mut egui::Ui, label: &str) {
    let text = RichText::new(label)
        .small()
        .color(ui.visuals().text_color())
        .underline();
    // A wrapping label in this row would give each line its own Tab stop.
    let text = egui::WidgetText::from(text).into_galley(
        ui,
        None,
        ui.available_width(),
        egui::TextStyle::Small,
    );
    let link = ui.link(text).on_hover_text("Show the overview");
    paint_focus(ui, &link, link.rect.expand(3.0), 4.0);
    if link.clicked() {
        reveal().leave(ui.ctx());
    }
}

/// The transport is visible even when the overview is below the window.
pub(super) fn limb_link(ui: &mut egui::Ui, label: &str) {
    let text = RichText::new(label).color(ui.visuals().warn_fg_color);
    if ui
        .button(text)
        .on_hover_text("Show the limb check in the overview")
        .clicked()
    {
        reveal().leave(ui.ctx());
    }
}

/// The list chooses once between an explicit jump, focus and playback.
#[derive(Default)]
pub(super) struct OverviewScroll {
    pub heading: Option<Rect>,
    pub line: Option<Rect>,
    pub follow_button: Option<egui::Id>,
}

/// Draws the overview below the rows, or says why there is none.
///
/// The picture is painted from the [`Sheet`] that the SVG file is written
/// from, only moved to where the panel is. A screen reader cannot see it, so
/// the heading of the panel says in words what it shows. `position` is the
/// audible position while playing. Returns the target of an explicit jump
/// from the transport and the line containing the audible beat.
pub(super) fn overview_panel(
    ui: &mut egui::Ui,
    cache: &mut OverviewCache,
    model: &Model,
    position: Option<&Position>,
    pattern_revision: u64,
    follow: &mut bool,
) -> OverviewScroll {
    let theme = theme::theme_of(ui);
    let jump = reveal().take(ui.ctx());

    glass_card(ui, theme, |ui| {
        let mut scroll = OverviewScroll::default();
        let heading = if matches!(cache.state(), OverviewState::Shown(_)) {
            // The picture has its own lines; an indent line beside it would be one too many.
            ui.visuals_mut().indent_has_left_vline = false;
            // The disabled header needs a different click target. Read the
            // real header's fold by its response ID, including egui's inner scope.
            let enabled = ui.is_enabled();
            let header = ui.scope_id().with("overview header");
            let conflict = ui.scope_id().with("limb conflict");
            let open = if enabled {
                jump.then_some(true)
            } else {
                ui.data(|data| data.get_temp::<egui::Id>(header))
                    .and_then(|id| egui::collapsing_header::CollapsingState::load(ui.ctx(), id))
                    .map(|state| state.is_open())
            };
            let panel = egui::CollapsingHeader::new(RichText::new(cache.summary()).strong())
                .id_salt(("overview", enabled))
                .default_open(true)
                .open(open)
                .show(ui, |ui| {
                    show_conflicts(ui, cache, conflict);
                    let width = ui.available_width();
                    let beat = position.and_then(|at| cache.playhead(at));
                    if let Some(sheet) = cache.sheet(width) {
                        if sheet.lines().len() > 1 {
                            ui.push_id(("follow", pattern_revision, enabled), |ui| {
                                let button = ui.checkbox(follow, "Follow playback");
                                scroll.follow_button = Some(button.id);
                                button.on_hover_text(
                                    "Keep the playing line in view. Scroll by hand to stop following.",
                                );
                            });
                        }
                        if let Some(legend) = sheet.hat_legend() {
                            ui.label(legend);
                        }
                        scroll.line = paint_overview(ui, sheet, model, beat);
                    }
                });
            if !panel.fully_open() {
                scroll.follow_button = None;
            }
            if enabled && panel.header_response.changed() {
                ui.data_mut(|data| data.insert_temp(header, panel.header_response.id));
            }
            panel.header_response
        } else {
            ui.add(
                egui::Label::new(RichText::new(cache.summary()).small().weak())
                    .sense(Sense::focusable_noninteractive()),
            )
        };
        paint_focus(ui, &heading, heading.rect, 4.0);
        *follow &= scroll.follow_button.is_some();
        scroll.heading = jump.then(|| {
            syzygy::focus::pass_to(ui.ctx(), heading.id);
            ui.min_rect()
        });
        scroll
    })
}

fn show_conflicts(ui: &mut egui::Ui, cache: &mut OverviewCache, id: egui::Id) {
    let count = cache.state().overview().map_or(0, |o| o.conflicts().len());
    let Some(last) = count.checked_sub(1) else {
        return;
    };
    let mut index = ui
        .data(|data| data.get_temp::<usize>(id).unwrap_or_default())
        .min(last);
    ui.horizontal_wrapped(|ui| {
        ui.label("Diamonds mark limb conflicts");
        if count > 1 {
            if ui.button("Previous conflict").clicked() {
                index = index.checked_sub(1).unwrap_or(last);
            }
            if ui.button("Next conflict").clicked() {
                index = (index + 1) % count;
            }
            ui.label(format!("{} of {count}", index + 1));
        }
    });
    ui.data_mut(|data| *data.get_temp_mut_or_default(id) = index);
    cache.conflict_at(index).into_iter().for_each(|advice| {
        ui.label(RichText::new(&advice.reason).strong());
        ui.label(&advice.steps);
        ui.weak(&advice.suggestion);
    });
}

/// Paints `sheet` where the next free space is. Only the lines in view are painted.
fn paint_overview(
    ui: &mut egui::Ui,
    sheet: &Sheet,
    model: &Model,
    beat: Option<f64>,
) -> Option<Rect> {
    let theme = theme::theme_of(ui);
    let colours = theme::palette(theme);
    let (area, _) =
        ui.allocate_exact_size(egui::vec2(sheet.width(), sheet.height()), Sense::hover());
    let painter = ui.painter();
    let visible = ui.clip_rect();
    let origin = area.min;
    let place = |rect: syzygy_export::Rect| {
        Rect::from_min_size(
            origin + egui::vec2(rect.x, rect.y),
            egui::vec2(rect.width, rect.height),
        )
    };
    // How strongly a lane is drawn: a track that is not heard is dimmed.
    let audible = super::audible_tracks(model);
    let strength = |lane: usize| look::lane_strength(audible.get(lane) == Some(&true));
    // The beat lines and the rules between lines are drawn alike.
    let grid = Stroke::new(look::GRID_WIDTH, colours.text_muted.gamma_multiply(0.3));
    let paint = |lane: usize| {
        let row = model.rows.get(lane);
        row.map_or(Paint::from(Instrument::Kick), |row| {
            (&row.instrument).into()
        })
    };
    for (number, line) in sheet.lines().iter().enumerate() {
        if origin.y + line.bottom < visible.top() || origin.y + line.top > visible.bottom() {
            continue;
        }
        for shape in sheet.line_shapes(number) {
            let rect = place(shape.rect);
            match &shape.role {
                Mark::LineRule => {
                    painter.hline(rect.x_range(), rect.top(), grid);
                }
                Mark::BeatLine => {
                    painter.vline(rect.left(), rect.y_range(), grid);
                }
                Mark::Step { lane, kind, piece } => {
                    let step = theme::step_look(theme, paint(*lane), *kind);
                    paint_overview_step(painter, rect, &step, strength(*lane), *piece);
                }
                Mark::Meeting { .. } => {
                    painter.rect_filled(rect, look::BAND_RADIUS, theme::meeting_band(theme));
                }
                Mark::MeetingRing {
                    lane,
                    conflict,
                    looser_hat,
                } => {
                    let strength = strength(*lane);
                    let colour = theme::meeting_mark(theme).gamma_multiply(strength);
                    let stroke = Stroke::new(look::RING_WIDTH, colour);
                    painter.rect_stroke(rect, look::RING_RADIUS, stroke, StrokeKind::Inside);
                    if *looser_hat {
                        let slash = place(shape.rect.slash());
                        let points = [slash.left_bottom(), slash.right_top()];
                        let ink = colours.text.gamma_multiply(strength);
                        let edge = theme::readable_ink(colours.text).gamma_multiply(strength);
                        painter.line_segment(points, Stroke::new(look::SLASH_OUTLINE, edge));
                        painter.line_segment(points, Stroke::new(look::SLASH_WIDTH, ink));
                    }
                    if *conflict {
                        let rect = place(shape.rect.diamond());
                        let ink = colours.warn.gamma_multiply(strength);
                        let edge = theme::readable_ink(colours.warn).gamma_multiply(strength);
                        painter.add(egui::Shape::convex_polygon(
                            vec![
                                rect.center_top(),
                                rect.right_center(),
                                rect.center_bottom(),
                                rect.left_center(),
                            ],
                            ink,
                            Stroke::new(1.0, edge),
                        ));
                    }
                }
                Mark::CycleEnd => {
                    painter.vline(
                        rect.left(),
                        rect.y_range(),
                        Stroke::new(look::CYCLE_END_WIDTH, colours.accent),
                    );
                }
                Mark::LaneLabel { lane, text } => {
                    let colour = colours.text.gamma_multiply(strength(*lane));
                    paint_label(painter, rect, text, look::LANE_LABEL_SIZE, colour);
                }
                Mark::BeatNumber { beat } => {
                    let size = look::BEAT_NUMBER_SIZE;
                    paint_label(painter, rect, &beat.to_string(), size, colours.text_muted);
                }
            }
        }
    }
    let head = sheet.playhead(beat?)?;
    let x = origin.x + head.x;
    let span = origin.y + head.top..=origin.y + head.bottom;
    painter.vline(x, span.clone(), theme::playhead_ring(theme));
    Some(Rect::from_x_y_ranges(x..=x, span))
}

/// Writes `text` at the left of `rect`, in the middle of its height.
fn paint_label(painter: &egui::Painter, rect: Rect, text: &str, size: f32, colour: Color32) {
    painter.text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(size),
        colour,
    );
}

/// Paints one piece of a step of the overview, `fade` as strong as `step` says.
///
/// A first piece, which runs on into the next line, is square at the right.
/// A piece that continues a step is a tail: a plain bar, fainter, with no
/// outline and no corners, so that it is not taken for a stroke of its own.
fn paint_overview_step(
    painter: &egui::Painter,
    rect: Rect,
    step: &theme::StepLook,
    fade: f32,
    piece: Piece,
) {
    if piece.is_tail() {
        let tail = fade * look::TAIL_STRENGTH;
        painter.rect_filled(rect, 0.0, step.fill.gamma_multiply(tail));
        return;
    }
    let round = egui::CornerRadius::from(look::STEP_RADIUS);
    let corners = if piece == Piece::First {
        egui::CornerRadius {
            ne: 0,
            se: 0,
            ..round
        }
    } else {
        round
    };
    painter.rect_filled(rect, corners, step.fill.gamma_multiply(fade));
    let outline = Stroke::new(step.outline.width, step.outline.color.gamma_multiply(fade));
    painter.rect_stroke(rect, corners, outline, StrokeKind::Inside);
}
