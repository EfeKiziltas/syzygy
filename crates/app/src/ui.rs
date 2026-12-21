//! Drawing code: the top bar, the track rows and the step grid.
//!
//! These functions only draw and report what the user did. Changes to the
//! cells go through [`Model`] methods, which keeps the rules in one place.

use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, CursorIcon, DragValue, EventFilter, FontId, Layout,
    Pos2, Rect, RichText, Role, ScrollArea, Sense, Shape, Stroke, StrokeKind, TextEdit, TextStyle,
    Theme, WidgetInfo,
};
use syzygy_audio::{MAX_TRACKS, VARIANTS, variant_name};
use syzygy_engine::{Instrument, Step, StepDuration, Tempo};
use syzygy_export::{Piece, Playhead, Role as Mark, Sheet, look};

use crate::menu::MenuAction;
use crate::reorder::{self, Extent};
use crate::theme;
use syzygy::model::{
    BPM_RANGE, EqChoice, MAX_CELL_LEN, Model, OverviewCache, OverviewState, Position, RowId,
    SoundChoice, StepChoice, StripChoice, TUPLET_RANGE, TrackRow, playhead_step, step_beats,
};

/// Width of one beat on screen. Step squares are sized from this, so tracks line up in time.
const PIXELS_PER_BEAT: f32 = 96.0;
/// Height of a step square.
const STEP_HEIGHT: f32 = 28.0;
/// Steps narrower than this do not get their symbol drawn.
const MIN_WIDTH_FOR_SYMBOL: f32 = 16.0;
/// Space around a step square so neighbours do not touch.
const STEP_GAP: f32 = 2.0;
/// The master card puts everything on one line when it is at least this wide.
const WIDE_MASTER_CARD: f32 = 910.0;
/// The width a track row keeps free at its right edge for its tools: the
/// volume slider, the Mute, Solo, equalizer and remove buttons, and the four
/// gaps between them (the gap is 8 points).
const ROW_TOOLS_WIDTH: f32 =
    ROW_VOLUME_SLOT + ROW_EQ_BUTTON_WIDTH + 3.0 * theme::CONTROL_HEIGHT + 4.0 * theme::GRID;
/// The room for a track's volume slider and the number beside it. Wide enough
/// for "100%", the widest, or the row would grow and push the next rows' tools out.
const ROW_VOLUME_SLOT: f32 = 128.0;
/// The width of the button that opens a track's equalizer.
const ROW_EQ_BUTTON_WIDTH: f32 = 44.0;
/// The width of a track's compact volume slider.
const ROW_VOLUME_WIDTH: f32 = 56.0;

/// The width of the handle that a track is dragged by.
const GRIP_WIDTH: f32 = 16.0;
/// How strongly the card of a track that is being dragged is drawn.
const DRAGGED_OPACITY: f32 = 0.45;
/// How thick the line that shows where a dragged track would land is.
const DROP_LINE_WIDTH: f32 = 3.0;

/// Something the user did to a row that needs the [`Model`] to act on it.
enum RowEdit {
    /// Left click on the step with this index.
    CycleStep(usize),
    /// Right click on the step with this index.
    ClearStep(usize),
    /// The new cell length.
    SetLength(usize),
    /// New text in the notation field.
    SetNotation(String),
    /// A new own tempo, or `None` to follow the master tempo again.
    SetOwnBpm(Option<Tempo>),
    /// A different sound was chosen from the list.
    SetSound(SoundChoice),
    /// The remove button.
    Remove,
    /// The row was moved, by its handle, to this place in the list.
    MoveTo(usize),
}

/// What the user is doing with the handle of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grip {
    /// Nothing, or a drag that was cancelled with Escape.
    Resting,
    /// The row is being dragged.
    Held,
    /// The row was let go of in this frame, to be dropped where the pointer is.
    Dropped,
}

/// What a row's handle says after one frame.
struct GripOutput {
    /// What is being done with the handle.
    grip: Grip,
    /// The place that an arrow key asked for, if one did.
    key_move: Option<usize>,
}

/// What the user did in a row's sound drop-down.
enum SoundPick {
    /// One of the listed sounds was chosen.
    Choose(SoundChoice),
    /// "Load WAV…" was chosen. The app opens the file dialog, not the drawing code.
    LoadFile,
}

/// What a row asks for after one frame.
struct RowOutput {
    /// Where the card of the row is on screen.
    card: Extent,
    /// What is being done with the row's handle.
    grip: Grip,
    /// A change for the model, if the user made one.
    edit: Option<RowEdit>,
    /// "Load WAV…" was chosen for this row.
    wants_file: bool,
}

/// The result of the last file action, shown next to the file buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// What happened, in a sentence.
    pub text: String,
    /// Whether it failed, which draws the text in the warning colour.
    pub is_error: bool,
}

/// Which of the export buttons can be pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exports {
    /// A file is being exported, so none of them can.
    Busy,
    /// MIDI and WAV can. The overview can only while it is shown.
    Ready {
        /// The overview is shown.
        overview_shown: bool,
    },
}

/// What the top bar shows besides the controls.
#[derive(Debug, Clone, Copy)]
pub struct TopBarInfo<'a> {
    /// How the pattern lines up again, in words.
    pub realignment: &'a str,
    /// The output latency, in words, once known.
    pub latency: Option<&'a str>,
    /// A sentence about a problem with the sound, drawn as a warning chip.
    pub audio_notice: Option<&'a str>,
    /// The result of the last file action.
    pub status: Option<&'a Status>,
    /// Which of the export buttons can be pressed.
    pub exports: Exports,
    /// There is a change to undo.
    pub can_undo: bool,
    /// There is an undone change to redo.
    pub can_redo: bool,
}

/// What the user did in the top bar during one frame.
#[derive(Debug, Default)]
pub struct TopBarOutput {
    /// The Play/Stop button was clicked.
    pub play_clicked: bool,
    /// A file button was clicked.
    pub file_action: Option<MenuAction>,
}

/// Draws the top bar and reports what was clicked.
///
/// `beat` is the playback position while playing, `None` otherwise. `info`
/// is everything else it shows.
pub fn top_bar(
    ui: &mut egui::Ui,
    bpm: &mut Tempo,
    master: &mut StripChoice,
    beat: Option<f64>,
    info: TopBarInfo<'_>,
) -> TopBarOutput {
    let theme = theme::theme_of(ui);
    egui::Panel::top("top_bar")
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            left: 0,
            right: 0,
            top: 8,
            bottom: 8,
        }))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = theme::GRID;
            let (play_clicked, file_action) = transport_card(ui, theme, bpm, beat, info);
            master_card(ui, theme, master);
            if let Some(notice) = info.audio_notice {
                chip(ui, theme, true, notice);
            }
            if let Some(status) = info.status {
                chip(ui, theme, status.is_error, &status.text);
            }
            // Room below the last card for its shadow, which the panel would clip.
            ui.add_space(theme::GRID);
            TopBarOutput {
                play_clicked,
                file_action,
            }
        })
        .inner
}

/// A glass chip with one line of text; `warn` gives it the warm warning tint.
fn chip(ui: &mut egui::Ui, theme: Theme, warn: bool, text: &str) {
    let colours = theme::palette(theme);
    theme::chip_frame(theme, warn).show(ui, |ui| {
        if warn {
            ui.colored_label(colours.warn, text);
        } else {
            ui.label(text);
        }
    });
}

/// Draws `card` as a glass card and puts the lit top edge on it.
fn glass_card<R>(
    ui: &mut egui::Ui,
    theme: Theme,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let card = theme::glass_frame(theme).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add_contents(ui)
    });
    let outer = card
        .response
        .rect
        .shrink2(egui::vec2(f32::from(theme::SIDE_MARGIN), 0.0));
    theme::paint_card_highlight(ui.painter(), theme, outer);
    card.inner
}

/// The first card: Play, tempo, the beat readout and how long the pattern takes
/// to realign on the first row, and the file buttons on a row of their own.
///
/// The first row wraps, so a long text moves down instead of running over
/// anything at any window width.
fn transport_card(
    ui: &mut egui::Ui,
    theme: Theme,
    bpm: &mut Tempo,
    beat: Option<f64>,
    info: TopBarInfo<'_>,
) -> (bool, Option<MenuAction>) {
    glass_card(ui, theme, |ui| {
        let play_clicked = ui
            .horizontal_wrapped(|ui| {
                let clicked = play_button(ui, theme, beat.is_some());
                ui.label(RichText::new("BPM").weak());
                tempo_control(ui, bpm).accessible_name("Tempo in beats per minute");
                if let Some(position) = beat {
                    // Musicians count from beat 1. Whole beats only: a readout that
                    // changed every tenth would force ten redraws per beat.
                    ui.label(RichText::new(format!("Beat {:.0}", position.floor() + 1.0)).strong());
                }
                ui.label(RichText::new(info.realignment).small().weak());
                if let Some(latency) = info.latency {
                    ui.label(RichText::new(latency).small().weak());
                }
                clicked
            })
            .inner;
        let file_action = ui.horizontal(|ui| file_buttons(ui, info)).inner;
        (play_clicked, file_action)
    })
}

/// A tempo control: a number that can be dragged or typed, kept in the engine's range.
fn tempo_control(ui: &mut egui::Ui, tempo: &mut Tempo) -> egui::Response {
    let mut bpm = tempo.bpm();
    let response = ui.add(DragValue::new(&mut bpm).range(BPM_RANGE).speed(0.5));
    *tempo = Tempo::clamped(bpm);
    response
}

/// The file buttons, in reading order, then Undo and Redo. The exports wait
/// while one is running, and Undo and Redo while there is nothing to do.
fn file_buttons(ui: &mut egui::Ui, info: TopBarInfo<'_>) -> Option<MenuAction> {
    let idle = !matches!(info.exports, Exports::Busy);
    let overview = matches!(
        info.exports,
        Exports::Ready {
            overview_shown: true
        }
    );
    let buttons = [
        ("Open…", MenuAction::Open, true),
        ("Save", MenuAction::Save, true),
        ("Save as…", MenuAction::SaveAs, true),
        ("Export MIDI…", MenuAction::ExportMidi, idle),
        ("Export WAV…", MenuAction::ExportWav, idle),
        ("Export overview…", MenuAction::ExportOverview, overview),
        ("Undo", MenuAction::Undo, info.can_undo),
        ("Redo", MenuAction::Redo, info.can_redo),
    ];
    let mut action = None;
    for (label, file_action, enabled) in buttons {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            action = Some(file_action);
        }
    }
    action
}

/// The big Play/Stop pill with its glyph. Returns whether it was clicked.
///
/// The glyph is drawn as a shape, not text, so it never depends on a font.
fn play_button(ui: &mut egui::Ui, theme: Theme, playing: bool) -> bool {
    let label = if playing { "Stop" } else { "Play" };
    let (rect, response) = ui.allocate_exact_size(theme::PLAY_SIZE, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let painter = ui.painter();
    let radius = rect.height() / 2.0;
    let fill = theme::play_fill(theme, playing, response.hovered());
    let glow = egui::epaint::Shadow {
        offset: [0, 3],
        blur: 10,
        spread: 0,
        color: fill.gamma_multiply(0.45),
    };
    painter.add(glow.as_shape(rect, radius));
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, egui::Color32::from_white_alpha(70)),
        StrokeKind::Inside,
    );
    let ink = egui::Color32::WHITE;
    let glyph_centre = Pos2::new(rect.left() + 28.0, rect.center().y);
    if playing {
        let square = Rect::from_center_size(glyph_centre, egui::vec2(12.0, 12.0));
        painter.rect_filled(square, 3.0, ink);
    } else {
        let (half_height, left, right) = (7.0, -4.0, 6.0);
        painter.add(Shape::convex_polygon(
            vec![
                glyph_centre + egui::vec2(left, -half_height),
                glyph_centre + egui::vec2(right, 0.0),
                glyph_centre + egui::vec2(left, half_height),
            ],
            ink,
            Stroke::NONE,
        ));
    }
    painter.text(
        Pos2::new(rect.left() + 44.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(16.0),
        ink,
    );
    response.clicked()
}

/// The master card: the master volume and equalizer, drawn like a track's.
///
/// On a narrow window the volume and the equalizer take a line each.
fn master_card(ui: &mut egui::Ui, theme: Theme, master: &mut StripChoice) {
    glass_card(ui, theme, |ui| {
        if ui.available_width() >= WIDE_MASTER_CARD {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Master").strong());
                channel_strip(ui, theme, master, "Master", None, StripPart::Both);
            });
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Master").strong());
                channel_strip(ui, theme, master, "Master", None, StripPart::Volume);
            });
            ui.horizontal(|ui| {
                channel_strip(ui, theme, master, "Master", None, StripPart::Equalizer);
            });
        }
    });
}

/// Which controls of a channel strip [`channel_strip`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StripPart {
    /// Just the volume slider.
    Volume,
    /// The three equalizer sliders and the reset button.
    Equalizer,
    /// Both, one after the other.
    Both,
}

/// Draws the controls of one channel strip, for the master and for every track alike.
///
/// The sliders edit `strip` directly; their ranges keep it valid. `scope` says
/// whose strip it is ("Master", "Track 3") and names the controls for screen
/// readers. `accent` colours the filled part of the sliders; `None` keeps the
/// theme's colour. Volume is in percent and the bands in whole decibels.
fn channel_strip(
    ui: &mut egui::Ui,
    theme: Theme,
    strip: &mut StripChoice,
    scope: &str,
    accent: Option<Color32>,
    part: StripPart,
) {
    // Slider handles must hide the rail behind them, so they get opaque fills.
    let [rest, hovered, pressed] = theme::slider_fills(theme);
    let visuals = ui.visuals_mut();
    visuals.widgets.inactive.bg_fill = rest;
    visuals.widgets.hovered.bg_fill = hovered;
    visuals.widgets.active.bg_fill = pressed;
    if let Some(accent) = accent {
        visuals.selection.bg_fill = accent;
    }
    if part != StripPart::Equalizer {
        ui.add(
            egui::Slider::new(&mut strip.volume, StripChoice::VOLUME_RANGE)
                .suffix("%")
                .trailing_fill(true)
                .handle_shape(egui::style::HandleShape::Circle),
        )
        .on_hover_text("Volume")
        .accessible_name(format!("{scope} volume"));
    }
    if part != StripPart::Volume {
        for (label, name, value) in [
            ("Low", "low", &mut strip.eq.low),
            ("Mid", "mid", &mut strip.eq.mid),
            ("High", "high", &mut strip.eq.high),
        ] {
            ui.label(RichText::new(label).weak());
            ui.add(
                egui::Slider::new(value, EqChoice::RANGE)
                    .suffix(" dB")
                    .integer()
                    .handle_shape(egui::style::HandleShape::Circle),
            )
            .accessible_name(format!("{scope} equalizer {name}"));
        }
        let clear = ui
            .add_enabled(!strip.eq.is_flat(), egui::Button::new("Reset"))
            .accessible_name(format!("Reset {} equalizer", scope.to_lowercase()));
        if clear.clicked() {
            strip.reset_eq();
        }
    }
}

/// What drawing the track list tells the app.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackListOutput {
    /// The index of the row whose "Load WAV…" entry was chosen, if any, so the app can ask for a file.
    pub wants_file: Option<usize>,
    /// The width in points of one beat of the overview's sheet, if its
    /// playhead line was drawn in view in this frame; `None` if not. It says
    /// how fast the line moves on screen, so how often the window must be
    /// drawn again for it to glide.
    pub overview_line_beat_width: Option<f32>,
    /// The height at which the line that shows where a dragged track would
    /// land was drawn; `None` when no track is being dragged to another place.
    pub drop_line: Option<f32>,
}

/// Draws one row per track, the "Add track" button and the overview.
///
/// `position` is the playback position while playing, `None` otherwise; the
/// rows and their playheads follow it. `overview_beat` is the master position
/// that the overview's playhead line is drawn at, which the app may smooth.
pub fn track_list(
    ui: &mut egui::Ui,
    model: &mut Model,
    position: Option<Position>,
    overview_beat: Option<f64>,
    overview: &mut OverviewCache,
) -> TrackListOutput {
    egui::CentralPanel::default()
        .frame(egui::Frame::new())
        .show(ui, |ui| {
            ScrollArea::vertical()
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = theme::GRID;
                    let mut pending = None;
                    let mut wants_file = None;
                    let mut cards = Vec::with_capacity(model.rows.len());
                    let mut grips = Vec::with_capacity(model.rows.len());
                    let master_bpm = model.bpm;
                    for (index, row) in model.rows.iter_mut().enumerate() {
                        let playhead =
                            position.map(|position| playhead_step(position.of_track(index), row));
                        let output = row_ui(ui, index, row, master_bpm, playhead);
                        if output.wants_file {
                            wants_file = Some(index);
                        }
                        cards.push(output.card);
                        grips.push(output.grip);
                        pending = output.edit.map(|edit| (index, edit)).or(pending);
                    }
                    let drag = drag_of(ui.ctx(), &grips, &cards);
                    let drop_line = drag.filter(|drag| !drag.dropped).and_then(|drag| {
                        reorder::drop_line(&cards, drag.from, drag.to, theme::GRID / 2.0)
                    });
                    if let Some(y) = drop_line {
                        paint_drop_line(ui, y);
                    }
                    // A track let go of moves; this wins over the edit of any row.
                    pending = drag
                        .filter(|drag| drag.dropped)
                        .map(|drag| (drag.from, RowEdit::MoveTo(drag.to)))
                        .or(pending);
                    if let Some((index, edit)) = pending {
                        apply(model, index, edit);
                    }
                    let has_room = model.rows.len() < MAX_TRACKS;
                    let add = ui
                        .horizontal(|ui| {
                            ui.add_space(f32::from(theme::SIDE_MARGIN));
                            ui.add_enabled(has_room, egui::Button::new("Add track"))
                                .clicked()
                        })
                        .inner;
                    if add {
                        model.add_row();
                    }
                    let overview_line_beat_width =
                        overview_panel(ui, overview, model, overview_beat);
                    ui.add_space(theme::GRID);
                    TrackListOutput {
                        wants_file,
                        overview_line_beat_width,
                        drop_line,
                    }
                })
                .inner
        })
        .inner
}

/// A track being dragged, and where it would land.
#[derive(Debug, Clone, Copy)]
struct Drag {
    /// The place of the track now.
    from: usize,
    /// The place it would take if it were let go of now.
    to: usize,
    /// It was let go of in this frame.
    dropped: bool,
}

/// The drag in progress or just ended, from what every handle did and where the cards are.
///
/// `None` when no handle is held, or when the pointer is not known.
fn drag_of(ctx: &egui::Context, grips: &[Grip], cards: &[Extent]) -> Option<Drag> {
    let from = grips.iter().position(|grip| *grip != Grip::Resting)?;
    let y = ctx.input(|input| input.pointer.interact_pos())?.y;
    Some(Drag {
        from,
        to: reorder::landing(cards, from, y),
        dropped: grips.get(from) == Some(&Grip::Dropped),
    })
}

/// Draws the line that shows, at height `y`, where a dragged track would land.
fn paint_drop_line(ui: &egui::Ui, y: f32) {
    let colour = theme::palette(theme::theme_of(ui)).accent;
    let span = ui
        .max_rect()
        .shrink2(egui::vec2(f32::from(theme::SIDE_MARGIN), 0.0))
        .x_range();
    ui.painter()
        .hline(span, y, Stroke::new(DROP_LINE_WIDTH, colour));
}

/// Draws the overview below the rows, or says why there is none.
///
/// The picture is painted from the [`Sheet`] that the SVG file is written
/// from, only moved to where the panel is. A screen reader cannot see it, so
/// the heading of the panel says in words what it shows. `beat` is the
/// playback position in master beats while playing. Says the width of a beat of
/// the sheet if the playhead line was drawn in view: `None` when there is no
/// `beat`, when the overview is not shown or is folded away, or when the line
/// is scrolled out of view.
fn overview_panel(
    ui: &mut egui::Ui,
    cache: &mut OverviewCache,
    model: &Model,
    beat: Option<f64>,
) -> Option<f32> {
    let theme = theme::theme_of(ui);
    let summary = cache.state().summary();
    glass_card(ui, theme, |ui| {
        if matches!(cache.state(), OverviewState::Shown(_)) {
            // The picture has its own lines; an indent line beside it would be one too many.
            ui.visuals_mut().indent_has_left_vline = false;
            let panel = egui::CollapsingHeader::new(RichText::new(summary).strong())
                .id_salt("overview")
                .default_open(true)
                .show(ui, |ui| {
                    let width = ui.available_width();
                    // The panel only gets here when there is an overview, and so a sheet.
                    // (Not an `if let`: its else would be a line that no test can reach.)
                    cache
                        .sheet(width)
                        .into_iter()
                        .find_map(|sheet| paint_overview(ui, sheet, model, beat))
                });
            // A folded panel never ran its body.
            panel.body_returned.flatten()
        } else {
            ui.label(RichText::new(summary).small().weak());
            None
        }
    })
}

/// Paints `sheet` where the next free space is. Only the lines in view are painted.
///
/// Says the width of a beat of `sheet` if the playhead line at `beat` was drawn
/// and lies in the visible area.
fn paint_overview(
    ui: &mut egui::Ui,
    sheet: &Sheet,
    model: &Model,
    beat: Option<f64>,
) -> Option<f32> {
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
    let strength = |lane: usize| look::lane_strength(model.is_audible(lane));
    // The beat lines and the rules between lines are drawn alike.
    let grid = Stroke::new(look::GRID_WIDTH, colours.text_muted.gamma_multiply(0.3));
    let instrument = |lane: usize| {
        model
            .rows
            .get(lane)
            .map_or(Instrument::Kick, |row| row.instrument)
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
                    let step = theme::step_look(theme, instrument(*lane), *kind);
                    paint_overview_step(painter, rect, &step, strength(*lane), *piece);
                }
                Mark::Restart { .. } => {
                    let stroke = Stroke::new(look::RESTART_WIDTH, theme::restart_mark(theme));
                    painter.vline(rect.left(), rect.y_range(), stroke);
                }
                Mark::Meeting { .. } => {
                    painter.rect_filled(rect, look::BAND_RADIUS, theme::meeting_band(theme));
                }
                Mark::MeetingRing { lane } => {
                    let colour = theme::meeting_mark(theme).gamma_multiply(strength(*lane));
                    let stroke = Stroke::new(look::RING_WIDTH, colour);
                    painter.rect_stroke(rect, look::RING_RADIUS, stroke, StrokeKind::Inside);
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
    let head = beat.and_then(|beat| sheet.playhead(beat));
    if let Some(head) = head {
        let x = origin.x + head.x;
        let span = origin.y + head.top..=origin.y + head.bottom;
        painter.vline(x, span, theme::playhead_ring(theme));
    }
    head.filter(|head| line_in_view(head, origin, visible))
        .map(|_| sheet.beat_width())
}

/// Whether any of the playhead line, drawn at `origin` plus its place on the
/// sheet, is inside `visible`.
///
/// The sheet is as wide as the window, but a pattern with very short steps
/// makes it wider, and the line can then be off to the right. The panel
/// scrolls only up and down, so the line can be above or below, too.
fn line_in_view(head: &Playhead, origin: egui::Pos2, visible: Rect) -> bool {
    visible.x_range().contains(origin.x + head.x)
        && origin.y + head.top <= visible.bottom()
        && origin.y + head.bottom >= visible.top()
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

/// Hands a row edit to the model.
fn apply(model: &mut Model, row: usize, edit: RowEdit) {
    match edit {
        RowEdit::CycleStep(step) => model.cycle_step(row, step),
        RowEdit::ClearStep(step) => model.clear_step(row, step),
        RowEdit::SetLength(length) => model.set_length(row, length),
        RowEdit::SetNotation(text) => model.set_notation(row, &text),
        RowEdit::SetOwnBpm(own_bpm) => model.set_own_bpm(row, own_bpm),
        RowEdit::SetSound(sound) => model.set_sound(row, sound),
        RowEdit::Remove => model.remove_row(row),
        RowEdit::MoveTo(place) => model.move_row(row, place),
    }
}

/// Draws one track. Instrument and step-duration choices change the row directly.
///
/// While the row's handle is being dragged the whole card is drawn faintly.
fn row_ui(
    ui: &mut egui::Ui,
    index: usize,
    row: &mut TrackRow,
    master_bpm: Tempo,
    playhead: Option<usize>,
) -> RowOutput {
    let mut edit = None;
    let mut wants_file = false;
    let mut grip = Grip::Resting;
    let theme = theme::theme_of(ui);
    let accent = theme::instrument_accent(row.instrument, theme);
    let card = ui.scope(|ui| {
        if is_held(ui.ctx(), row.id) {
            ui.multiply_opacity(DRAGGED_OPACITY);
        }
        glass_card(ui, theme, |ui| {
            ui.spacing_mut().item_spacing.y = theme::GRID;
            let eq_open_id = ui.make_persistent_id(("equalizer open", row.id));
            let eq_open = ui
                .data(|data| data.get_temp::<bool>(eq_open_id))
                .unwrap_or(false);
            // The tools sit in a fixed place at the card's right edge, found from
            // the edge and not from where the controls on the left ended, so they
            // line up from row to row however the controls wrap. The controls wrap
            // in the room that is left.
            ui.horizontal_top(|ui| {
                let line = ui.available_rect_before_wrap();
                let controls_width = (line.width() - ROW_TOOLS_WIDTH).max(0.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(controls_width, 0.0),
                    Layout::left_to_right(Align::Center).with_main_wrap(true),
                    |ui| {
                        let handle = grip_handle(ui, theme, index, row.id);
                        grip = handle.grip;
                        edit = handle.key_move.map(RowEdit::MoveTo);
                        instrument_dot(ui, theme, row.instrument);
                        instrument_picker(ui, index, row);
                        match sound_picker(ui, index, row) {
                            Some(SoundPick::Choose(sound)) => {
                                edit = Some(RowEdit::SetSound(sound));
                            }
                            Some(SoundPick::LoadFile) => wants_file = true,
                            None => {}
                        }
                        step_picker(ui, index, row);
                        if let Some(tempo_edit) =
                            own_tempo_controls(ui, index, row.own_bpm, master_bpm)
                        {
                            edit = Some(tempo_edit);
                        }
                        if let Some(length) = length_buttons(ui, index, row.cell.len().get()) {
                            edit = Some(RowEdit::SetLength(length));
                        }
                        let mut draft = row.notation.clone();
                        let response = ui.add(
                            TextEdit::singleline(&mut draft)
                                .font(TextStyle::Monospace)
                                .desired_width(128.0),
                        );
                        if response.changed() {
                            edit = Some(RowEdit::SetNotation(draft));
                        }
                        response.accessible_name(format!("Track {} notation", index + 1));
                    },
                );
                let tools = Rect::from_min_size(
                    Pos2::new(line.right() - ROW_TOOLS_WIDTH, line.top()),
                    egui::vec2(ROW_TOOLS_WIDTH, theme::CONTROL_HEIGHT),
                );
                let builder = egui::UiBuilder::new()
                    .max_rect(tools)
                    .layout(Layout::left_to_right(Align::Center));
                let removed = ui
                    .scope_builder(builder, |ui| row_tools(ui, index, row, accent, eq_open_id))
                    .inner;
                if removed {
                    edit = Some(RowEdit::Remove);
                }
            });
            if eq_open {
                ui.horizontal_wrapped(|ui| {
                    let scope = format!("Track {}", index + 1);
                    channel_strip(
                        ui,
                        theme,
                        &mut row.strip,
                        &scope,
                        Some(accent),
                        StripPart::Equalizer,
                    );
                });
            }
            if let Some(error) = &row.notation_error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if let Some(step_edit) = step_grid(ui, index, row, master_bpm, playhead) {
                edit = Some(step_edit);
            }
        });
    });
    let rect = card.response.rect;
    RowOutput {
        card: Extent {
            top: rect.top(),
            bottom: rect.bottom(),
        },
        grip,
        edit,
        wants_file,
    }
}

/// What names the handle of a row for egui. It follows the row, not its place.
fn grip_id(row: RowId) -> egui::Id {
    egui::Id::NULL.with(("track handle", row))
}

/// Whether the handle of `row` is being dragged.
fn is_held(ctx: &egui::Context, row: RowId) -> bool {
    ctx.is_being_dragged(grip_id(row))
}

/// Works out what is being done with a handle: held, let go of, or cancelled.
///
/// egui ends a drag when Escape is pressed, and says so like a release; the
/// row must not be dropped then.
fn grip_of(ui: &egui::Ui, response: &egui::Response) -> Grip {
    let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
    match (response.dragged(), response.drag_stopped(), cancelled) {
        (true, _, _) => Grip::Held,
        (false, true, false) => Grip::Dropped,
        (false, true, true) | (false, false, _) => Grip::Resting,
    }
}

/// The handle at the left of a row: a grip to drag the row up or down by.
///
/// With the keyboard on it, the arrow keys up and down move the row one place.
fn grip_handle(ui: &mut egui::Ui, theme: Theme, index: usize, row: RowId) -> GripOutput {
    let id = grip_id(row);
    let (_, rect) = ui.allocate_space(egui::vec2(GRIP_WIDTH, theme::CONTROL_HEIGHT));
    let response = ui.interact(rect, id, Sense::drag());
    let label = format!("Track {} handle", index + 1);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
    let response = response
        .on_hover_text("Drag to reorder")
        .on_hover_cursor(CursorIcon::Grab);
    if response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
    let strength = if response.hovered() || response.has_focus() || response.dragged() {
        1.0
    } else {
        0.55
    };
    let colour = theme::palette(theme).text_muted.gamma_multiply(strength);
    paint_grip(ui.painter(), rect, colour);
    paint_focus(ui, &response, rect);
    // The arrow keys are this handle's while it has the keyboard, and do not move the focus on.
    let arrows = EventFilter {
        vertical_arrows: true,
        ..EventFilter::default()
    };
    ui.memory_mut(|memory| memory.set_focus_lock_filter(id, arrows));
    let pressed = |key| {
        response.has_focus() && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key))
    };
    let place = if pressed(egui::Key::ArrowUp) {
        index.saturating_sub(1)
    } else if pressed(egui::Key::ArrowDown) {
        index + 1
    } else {
        index
    };
    GripOutput {
        grip: grip_of(ui, &response),
        key_move: (place != index).then_some(place),
    }
}

/// Paints two columns of three dots in the middle of `rect`.
fn paint_grip(painter: &egui::Painter, rect: Rect, colour: Color32) {
    let centre = rect.center();
    for column in [-3.0, 3.0] {
        for line in [-6.0, 0.0, 6.0] {
            painter.circle_filled(centre + egui::vec2(column, line), 1.5, colour);
        }
    }
}

/// Rings `rect` while the keyboard is on the handle, so it can be seen.
fn paint_focus(ui: &egui::Ui, response: &egui::Response, rect: Rect) {
    if response.has_focus() {
        let stroke = ui.visuals().selection.stroke;
        ui.painter()
            .rect_stroke(rect.shrink(1.0), 4.0, stroke, StrokeKind::Inside);
    }
}

/// The tools at the right of a row, left to right: the volume, Mute, Solo, the
/// button that opens the equalizer, and the remove button, which is what the
/// result says was clicked.
///
/// Everything has a fixed width, so the group is exactly [`ROW_TOOLS_WIDTH`]
/// wide and lines up from row to row.
fn row_tools(
    ui: &mut egui::Ui,
    index: usize,
    row: &mut TrackRow,
    accent: Color32,
    eq_open_id: egui::Id,
) -> bool {
    let theme = theme::theme_of(ui);
    let eq_open = ui
        .data(|data| data.get_temp::<bool>(eq_open_id))
        .unwrap_or(false);
    // The volume gets a slot of its own, kept at its full width (egui
    // would take only what is used), so the buttons after it do not
    // move when the number beside the slider gets longer or shorter.
    let slot = egui::vec2(ROW_VOLUME_SLOT, theme::CONTROL_HEIGHT);
    ui.allocate_ui_with_layout(slot, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(slot);
        ui.spacing_mut().slider_width = ROW_VOLUME_WIDTH;
        let scope = format!("Track {}", index + 1);
        let part = StripPart::Volume;
        channel_strip(ui, theme, &mut row.strip, &scope, Some(accent), part);
    });
    // Little padding: the widest letter (an M) and the × must still fit in
    // their squares, or the group would grow past its width and push the
    // tools of the rows below out of line.
    ui.spacing_mut().button_padding.x = 4.0;
    let number = index + 1;
    let mute = theme::mute_look(theme);
    let solo = theme::solo_look(theme);
    if toggle_button(ui, "M", row.muted, mute, &format!("Track {number} mute")) {
        row.muted = !row.muted;
    }
    if toggle_button(ui, "S", row.solo, solo, &format!("Track {number} solo")) {
        row.solo = !row.solo;
    }
    // Something set behind the closed section is shown in bold.
    let label = RichText::new("EQ");
    let label = if row.strip.eq.is_flat() {
        label
    } else {
        label.strong()
    };
    let toggle = ui
        .add_sized(
            [ROW_EQ_BUTTON_WIDTH, theme::CONTROL_HEIGHT],
            egui::Button::selectable(eq_open, label).frame_when_inactive(true),
        )
        .on_hover_text("Show the equalizer")
        .accessible_name(format!("Track {number} equalizer"));
    if toggle.clicked() {
        ui.data_mut(|data| data.insert_temp(eq_open_id, !eq_open));
    }
    ui.add(
        egui::Button::new("×").min_size(egui::vec2(theme::CONTROL_HEIGHT, theme::CONTROL_HEIGHT)),
    )
    .on_hover_text("Remove this track")
    .accessible_name(format!("Remove track {number}"))
    .clicked()
}

/// A square toggle button with one letter, such as Mute or Solo. While it is
/// `on` it is filled as `look` says. Returns whether it was clicked.
fn toggle_button(
    ui: &mut egui::Ui,
    letter: &str,
    on: bool,
    look: theme::ToggleLook,
    name: &str,
) -> bool {
    let saved = ui.visuals().selection;
    let selection = &mut ui.visuals_mut().selection;
    selection.bg_fill = look.fill;
    selection.stroke.color = look.ink;
    let response = ui
        .add_sized(
            [theme::CONTROL_HEIGHT, theme::CONTROL_HEIGHT],
            egui::Button::selectable(on, letter).frame_when_inactive(true),
        )
        .accessible_name(name);
    ui.visuals_mut().selection = saved;
    response.clicked()
}

/// A small dot in the instrument's colour, in front of the track's controls.
fn instrument_dot(ui: &mut egui::Ui, theme: Theme, instrument: Instrument) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, theme::CONTROL_HEIGHT), Sense::hover());
    let colour = theme::instrument_accent(instrument, theme);
    let centre = rect.center();
    ui.painter()
        .circle_filled(centre, 8.0, colour.gamma_multiply(0.25));
    ui.painter().circle_filled(centre, 4.5, colour);
}

/// The instrument drop-down.
fn instrument_picker(ui: &mut egui::Ui, index: usize, row: &mut TrackRow) {
    let combo = ComboBox::from_id_salt(("instrument", row.id))
        .selected_text(row.instrument.name())
        .width(98.0)
        .show_ui(ui, |ui| {
            for instrument in Instrument::ALL {
                ui.selectable_value(&mut row.instrument, instrument, instrument.name());
            }
        });
    combo
        .response
        .accessible_name(format!("Track {} instrument", index + 1));
}

/// The sound drop-down: the built-in sounds, the loaded file if any, and "Load WAV…".
fn sound_picker(ui: &mut egui::Ui, index: usize, row: &TrackRow) -> Option<SoundPick> {
    let mut edit = None;
    let combo = ComboBox::from_id_salt(("sound", row.id))
        .selected_text(row.sound_label())
        .width(100.0)
        .show_ui(ui, |ui| {
            for variant in 0..VARIANTS {
                let selected = row.sound == SoundChoice::Builtin(variant);
                let name = variant_name(row.instrument, variant);
                if ui.selectable_label(selected, name).clicked() {
                    edit = Some(SoundPick::Choose(SoundChoice::Builtin(variant)));
                }
            }
            if matches!(row.sound, SoundChoice::Custom(_)) {
                // The current file, shown as chosen; clicking it changes nothing.
                let _ = ui.selectable_label(true, row.sound_label());
            }
            if ui.selectable_label(false, "Load WAV…").clicked() {
                edit = Some(SoundPick::LoadFile);
            }
        });
    combo
        .response
        .accessible_name(format!("Track {} sound", index + 1));
    edit
}

/// The step-duration drop-down, plus the two numbers when a tuplet is chosen.
fn step_picker(ui: &mut egui::Ui, index: usize, row: &mut TrackRow) {
    let selected = match row.step {
        StepChoice::Tuplet { .. } => "Tuplet".to_owned(),
        preset => preset.label(),
    };
    let combo = ComboBox::from_id_salt(("step", row.id))
        .selected_text(selected)
        .width(84.0)
        .show_ui(ui, |ui| {
            for preset in StepChoice::PRESETS {
                ui.selectable_value(&mut row.step, preset, preset.label());
            }
            let is_tuplet = matches!(row.step, StepChoice::Tuplet { .. });
            if ui.selectable_label(is_tuplet, "Tuplet").clicked() && !is_tuplet {
                row.step = StepChoice::DEFAULT_TUPLET;
            }
        });
    combo
        .response
        .accessible_name(format!("Track {} step duration", index + 1));
    if let StepChoice::Tuplet { strokes, beats } = &mut row.step {
        ui.add(DragValue::new(strokes).range(TUPLET_RANGE))
            .accessible_name(format!("Track {} tuplet strokes", index + 1));
        ui.label("strokes over");
        ui.add(DragValue::new(beats).range(TUPLET_RANGE))
            .accessible_name(format!("Track {} tuplet beats", index + 1));
        ui.label("beats");
    }
}

/// The "Own tempo" checkbox and, when it is checked, the tempo control.
///
/// Returns a [`RowEdit::SetOwnBpm`] if the user changed something; it holds
/// `None` when the track follows the master tempo again. Checking the box starts from the
/// master tempo, so the track sounds unchanged until the number is dragged.
fn own_tempo_controls(
    ui: &mut egui::Ui,
    index: usize,
    own_bpm: Option<Tempo>,
    master_bpm: Tempo,
) -> Option<RowEdit> {
    let mut change = None;
    let mut enabled = own_bpm.is_some();
    if ui
        .checkbox(&mut enabled, "Own tempo")
        .accessible_name(format!("Track {} own tempo", index + 1))
        .changed()
    {
        change = Some(RowEdit::SetOwnBpm(enabled.then_some(master_bpm)));
    }
    if let Some(mut tempo) = own_bpm {
        let response = tempo_control(ui, &mut tempo)
            .accessible_name(format!("Track {} own tempo BPM", index + 1));
        if response.changed() {
            change = Some(RowEdit::SetOwnBpm(Some(tempo)));
        }
    }
    change
}

/// The length with its minus and plus buttons; returns the new length if one was pressed.
fn length_buttons(ui: &mut egui::Ui, index: usize, length: usize) -> Option<usize> {
    let label = format!("{length} steps");
    // The three parts are one group: if they do not fit in what is left of the
    // line, the whole group moves to the next line instead of being cut in two
    // (a lone "+" at the start of a line).
    let label_width = ui
        .painter()
        .layout_no_wrap(
            label.clone(),
            TextStyle::Body.resolve(ui.style()),
            egui::Color32::WHITE,
        )
        .size()
        .x;
    let spacing = ui.spacing().item_spacing.x;
    let group_width = 2.0 * theme::CONTROL_HEIGHT + label_width + 2.0 * spacing;
    if ui.available_size_before_wrap().x < group_width {
        ui.end_row();
    }
    let mut new_length = None;
    if ui
        .add_enabled(length > 1, egui::Button::new("-"))
        .on_hover_text("Shorter cell")
        .accessible_name(format!("Track {} shorter cell", index + 1))
        .clicked()
    {
        new_length = Some(length.saturating_sub(1));
    }
    ui.label(RichText::new(label).weak());
    if ui
        .add_enabled(length < MAX_CELL_LEN, egui::Button::new("+"))
        .on_hover_text("Longer cell")
        .accessible_name(format!("Track {} longer cell", index + 1))
        .clicked()
    {
        new_length = Some(length.saturating_add(1));
    }
    new_length
}

fn step_grid(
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
                    response.widget_info(|| {
                        WidgetInfo::labeled(
                            Role::Button,
                            true,
                            format!(
                                "Track {} step {}: {}",
                                index + 1,
                                step_index + 1,
                                step_name(*step)
                            ),
                        )
                    });
                    if response.clicked() {
                        edit = Some(RowEdit::CycleStep(step_index));
                    }
                    if response.secondary_clicked() {
                        edit = Some(RowEdit::ClearStep(step_index));
                    }
                    let is_playhead = playhead == Some(step_index);
                    paint_step(
                        ui,
                        rect.shrink(STEP_GAP),
                        *step,
                        row.instrument,
                        is_playhead,
                    );
                }
            });
        });
    edit
}

/// Draws one step tile: a rounded square in the instrument's colour, its symbol
/// in the middle and, for the step being played, a bright ring with a glow.
fn paint_step(
    ui: &egui::Ui,
    rect: egui::Rect,
    step: Step,
    instrument: Instrument,
    is_playhead: bool,
) {
    let theme = theme::theme_of(ui);
    let look = theme::step_look(theme, instrument, step);
    let painter = ui.painter();
    let radius = f32::from(theme::TILE_RADIUS);
    let mut fill = look.fill;
    if is_playhead {
        painter.add(theme::playhead_glow(theme, instrument).as_shape(rect, radius));
        if !step.is_sounding() {
            // A rest under the playhead lights up faintly, so the ring has something to hold.
            fill = theme::instrument_accent(instrument, theme).gamma_multiply(0.3);
        }
    }
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(rect, radius, look.outline, StrokeKind::Inside);
    if rect.width() >= MIN_WIDTH_FOR_SYMBOL && step.is_sounding() {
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

#[cfg(test)]
mod tests {
    use std::error::Error;

    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use syzygy::model::{Model, OverviewCache, Position};
    use syzygy_export::Playhead;

    use super::{Rect, TrackListOutput, line_in_view, track_list};
    use crate::theme;

    /// What the track list is given, and what it said last.
    struct Panel {
        model: Model,
        overview: OverviewCache,
        playing: bool,
        said: Option<TrackListOutput>,
    }

    /// A harness of `height` points that draws the track list of a default
    /// pattern (or of one with a track on its own tempo), playing at beat 1.3 or not.
    fn panel(playing: bool, own_tempo: bool, height: f32) -> Harness<'static, Panel> {
        let mut model = Model::default();
        if own_tempo {
            model.set_own_bpm(0, Some(syzygy_engine::Tempo::clamped(150)));
        }
        let overview = OverviewCache::new(
            &model.pattern(),
            model.rows.iter().any(|row| row.own_bpm.is_some()),
        );
        let panel = Panel {
            model,
            overview,
            playing,
            said: None,
        };
        let harness = Harness::builder()
            .with_size(egui::vec2(1000.0, height))
            .build_ui_state(
                |ui, panel: &mut Panel| {
                    let position = panel.playing.then(|| Position::steady(1.3));
                    panel.said = Some(track_list(
                        ui,
                        &mut panel.model,
                        position,
                        position.map(|position| position.beats),
                        &mut panel.overview,
                    ));
                },
                panel,
            );
        theme::install(&harness.ctx);
        harness
    }

    /// The beat width the last frame reported; `None` before any frame, too.
    fn in_view(harness: &Harness<'static, Panel>) -> Option<f32> {
        harness
            .state()
            .said
            .and_then(|said| said.overview_line_beat_width)
    }

    #[test]
    fn the_overview_playhead_is_in_view_while_playing() {
        let mut harness = panel(true, false, 900.0);
        harness.run();
        let width = in_view(&harness);
        assert!(width.is_some_and(|width| width.is_finite() && width > 0.0));
    }

    #[test]
    fn the_overview_beat_width_follows_the_width_of_the_window() {
        let narrow = {
            let mut harness = panel(true, false, 900.0);
            harness.set_size(egui::vec2(700.0, 900.0));
            harness.run();
            in_view(&harness)
        };
        let mut harness = panel(true, false, 900.0);
        harness.run();
        let wide = in_view(&harness);
        assert!(narrow.is_some() && wide.is_some(), "{narrow:?} {wide:?}");
        assert!(narrow < wide);
    }

    #[test]
    fn the_overview_playhead_is_not_in_view_when_not_playing() {
        let mut harness = panel(false, false, 900.0);
        harness.run();
        assert_eq!(in_view(&harness), None);
    }

    #[test]
    fn the_overview_playhead_is_not_in_view_without_an_overview() {
        let mut harness = panel(true, true, 900.0);
        harness.run();
        assert_eq!(in_view(&harness), None);
    }

    #[test]
    fn the_overview_playhead_is_not_in_view_when_the_panel_is_folded() {
        let mut harness = panel(true, false, 900.0);
        harness.run();
        assert!(in_view(&harness).is_some());
        harness.get_by_label_contains("Overview: ").click();
        harness.run();
        assert_eq!(in_view(&harness), None);
    }

    #[test]
    fn the_overview_playhead_is_not_in_view_when_scrolled_out_of_view() {
        // The window is too short to reach the overview below the rows.
        let mut harness = panel(true, false, 120.0);
        harness.run();
        assert_eq!(in_view(&harness), None);
    }

    /// Scrolls the track list by `points` (positive is down), and lets it settle.
    fn scroll_down(harness: &mut Harness<'static, Panel>, points: f32) {
        harness.event(egui::Event::PointerMoved(egui::pos2(200.0, 100.0)));
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -points),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(20);
    }

    #[test]
    fn the_overview_playhead_is_not_in_view_when_scrolled_off_above() -> Result<(), Box<dyn Error>>
    {
        // A narrow window makes an overview of four lines, the first of which
        // has the playhead at beat 1.3, in a window that shows less than two.
        let mut harness = panel(true, false, 200.0);
        harness.set_size(egui::vec2(500.0, 200.0));
        harness.run();
        assert_eq!(in_view(&harness), None, "below the window to begin with");
        // Scrolling down brings the first line into view...
        (0..30)
            .find(|_| {
                scroll_down(&mut harness, 60.0);
                in_view(&harness).is_some()
            })
            .ok_or("the line never came into view")?;
        // ...and scrolling on to the end of the list takes it out at the top.
        scroll_down(&mut harness, 5_000.0);
        assert_eq!(in_view(&harness), None);
        Ok(())
    }

    // ---- reordering the tracks by their handles --------------------------------

    /// The names of the rows, top to bottom.
    fn ids(harness: &Harness<'static, Panel>) -> Vec<u64> {
        harness
            .state()
            .model
            .rows
            .iter()
            .map(|row| row.id.get())
            .collect()
    }

    /// The same names in the order `order` (indexes of `before`) picks.
    fn picked(before: &[u64], order: &[usize]) -> Vec<u64> {
        order
            .iter()
            .filter_map(|index| before.get(*index).copied())
            .collect()
    }

    /// The middle of the handle of track `number`.
    fn handle(harness: &Harness<'static, Panel>, number: usize) -> egui::Pos2 {
        harness
            .get_by_label(&format!("Track {number} handle"))
            .rect()
            .center()
    }

    /// Where the drop line was drawn in the last frame.
    fn drop_line(harness: &Harness<'static, Panel>) -> Option<f32> {
        harness.state().said.and_then(|said| said.drop_line)
    }

    /// Presses on the handle of track `from` and moves to `to` in two steps,
    /// the way a hand does, and leaves the button down.
    fn drag_between(harness: &mut Harness<'static, Panel>, from: usize, to: egui::Pos2) {
        let start = handle(harness, from);
        harness.hover_at(start);
        harness.step();
        harness.drag_at(start);
        harness.step();
        harness.hover_at(start + (to - start) * 0.5);
        harness.step();
        harness.hover_at(to);
        harness.run();
    }

    #[test]
    fn dragging_a_handle_down_past_a_row_moves_the_row_there() {
        let mut harness = panel(false, false, 900.0);
        harness.run();
        let before = ids(&harness);
        // Track 4's handle is in the upper half of its card: track 1 lands before track 4.
        let target = handle(&harness, 4);
        drag_between(&mut harness, 1, target);
        assert!(drop_line(&harness).is_some(), "no line while dragging");
        // Nothing moves until the button is let go.
        assert_eq!(ids(&harness), before);
        harness.drop_at(target);
        harness.run();
        assert_eq!(ids(&harness), picked(&before, &[1, 2, 0, 3]));
        assert_eq!(drop_line(&harness), None);
        harness.get_by_label("Track 3 handle");
    }

    #[test]
    fn dragging_a_handle_up_moves_the_row_before_the_one_it_is_over() {
        let mut harness = panel(false, false, 900.0);
        harness.run();
        let before = ids(&harness);
        let target = handle(&harness, 2) - egui::vec2(0.0, 20.0);
        drag_between(&mut harness, 4, target);
        harness.drop_at(target);
        harness.run();
        assert_eq!(ids(&harness), picked(&before, &[0, 3, 1, 2]));
    }

    #[test]
    fn dragging_to_the_very_end_puts_the_row_last_and_to_the_top_first() {
        let mut harness = panel(false, false, 900.0);
        harness.run();
        let before = ids(&harness);
        let below = handle(&harness, 4) + egui::vec2(0.0, 400.0);
        drag_between(&mut harness, 1, below);
        harness.drop_at(below);
        harness.run();
        assert_eq!(ids(&harness), picked(&before, &[1, 2, 3, 0]));
        let above = handle(&harness, 1) - egui::vec2(0.0, 10.0);
        drag_between(&mut harness, 4, above);
        harness.drop_at(above);
        harness.run();
        assert_eq!(ids(&harness), before);
    }

    #[test]
    fn the_line_shows_only_while_a_row_is_dragged_to_another_place() {
        let mut harness = panel(false, false, 900.0);
        harness.run();
        assert_eq!(drop_line(&harness), None);
        let own_place = handle(&harness, 2);
        drag_between(&mut harness, 2, own_place);
        // Over its own place the row would not move, so there is nothing to show.
        assert_eq!(drop_line(&harness), None);
        let other = handle(&harness, 4);
        harness.hover_at(other);
        harness.run();
        let line = drop_line(&harness);
        assert!(line.is_some_and(|y| y > own_place.y));
        // Back over its own place the line goes again, and so it does when it is let go of.
        harness.hover_at(own_place);
        harness.run();
        assert_eq!(drop_line(&harness), None);
        harness.hover_at(other);
        harness.run();
        harness.drop_at(other);
        harness.run();
        assert_eq!(drop_line(&harness), None);
    }

    #[test]
    fn the_dragged_row_is_drawn_faintly_and_only_while_it_is_held() {
        let mut harness = panel(false, false, 900.0);
        harness.run();
        let usual = faint_texts(&harness);
        let target = handle(&harness, 3);
        drag_between(&mut harness, 1, target);
        assert!(
            faint_texts(&harness) > usual,
            "nothing is faint while dragging"
        );
        harness.drop_at(target);
        harness.run();
        assert_eq!(faint_texts(&harness), usual);
    }

    /// How many texts of the last frame are not fully opaque. Dimming a card
    /// makes all of its texts so.
    fn faint_texts(harness: &Harness<'static, Panel>) -> usize {
        fn count(shape: &egui::Shape, found: &mut usize) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| count(shape, found)),
                egui::Shape::Text(text) => *found += usize::from(text.fallback_color.a() < 255),
                _ => {}
            }
        }
        let mut found = 0;
        for clipped in &harness.output().shapes {
            count(&clipped.shape, &mut found);
        }
        found
    }

    #[test]
    fn escape_cancels_a_drag_and_letting_go_afterwards_moves_nothing() {
        let mut harness = panel(false, false, 900.0);
        harness.run();
        let before = ids(&harness);
        let usual = faint_texts(&harness);
        let target = handle(&harness, 4);
        drag_between(&mut harness, 1, target);
        assert!(drop_line(&harness).is_some());
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert_eq!(drop_line(&harness), None);
        assert_eq!(faint_texts(&harness), usual);
        harness.drop_at(target);
        harness.run();
        assert_eq!(ids(&harness), before);
        // The next drag is not cancelled by the one before.
        drag_between(&mut harness, 1, target);
        harness.drop_at(target);
        harness.run();
        assert_eq!(ids(&harness), picked(&before, &[1, 2, 0, 3]));
    }

    /// Puts the keyboard on the handle of track `number`.
    fn focus_handle(harness: &mut Harness<'static, Panel>, number: usize) {
        harness
            .get_by_label(&format!("Track {number} handle"))
            .focus();
        harness.run();
    }

    #[test]
    fn the_arrow_keys_on_a_handle_move_the_row_one_place_and_the_handle_keeps_the_keyboard() {
        let mut harness = panel(false, false, 900.0);
        harness.run();
        let before = ids(&harness);
        focus_handle(&mut harness, 2);
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(ids(&harness), picked(&before, &[0, 2, 1, 3]));
        // The same track's handle has the keyboard: it is the third now.
        assert!(harness.get_by_label("Track 3 handle").is_focused());
        harness.key_press(egui::Key::ArrowUp);
        harness.run();
        harness.key_press(egui::Key::ArrowUp);
        harness.run();
        assert_eq!(ids(&harness), picked(&before, &[1, 0, 2, 3]));
        assert!(harness.get_by_label("Track 1 handle").is_focused());
    }

    #[test]
    fn the_arrow_keys_at_the_ends_of_the_list_change_nothing() {
        let mut harness = panel(false, false, 900.0);
        harness.run();
        let before = ids(&harness);
        focus_handle(&mut harness, 1);
        harness.key_press(egui::Key::ArrowUp);
        harness.run();
        assert_eq!(ids(&harness), before);
        assert!(harness.get_by_label("Track 1 handle").is_focused());
        focus_handle(&mut harness, 4);
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(ids(&harness), before);
        assert!(harness.get_by_label("Track 4 handle").is_focused());
    }

    #[test]
    fn the_arrow_keys_do_nothing_to_a_row_unless_its_handle_has_the_keyboard() {
        let mut harness = panel(false, false, 900.0);
        harness.run();
        let before = ids(&harness);
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(ids(&harness), before);
    }

    #[test]
    fn a_line_is_in_view_only_where_the_window_shows_it() {
        let origin = egui::pos2(10.0, 100.0);
        let visible = Rect::from_min_max(egui::pos2(0.0, 150.0), egui::pos2(500.0, 400.0));
        let line = |x: f32, top: f32, bottom: f32| Playhead {
            line: 0,
            x,
            top,
            bottom,
        };
        // Drawn from y = 160 to 260.
        assert!(line_in_view(&line(100.0, 60.0, 160.0), origin, visible));
        // Just above (its bottom at 140 is over the top edge at 150), and just below.
        assert!(!line_in_view(&line(100.0, 0.0, 49.0), origin, visible));
        assert!(!line_in_view(&line(100.0, 301.0, 400.0), origin, visible));
        // Touching the top and bottom edges still counts.
        assert!(line_in_view(&line(100.0, 0.0, 50.0), origin, visible));
        assert!(line_in_view(&line(100.0, 300.0, 400.0), origin, visible));
        // Off to the right (past 500) or the left (before 0).
        assert!(!line_in_view(&line(491.0, 100.0, 200.0), origin, visible));
        assert!(!line_in_view(&line(-11.0, 100.0, 200.0), origin, visible));
        assert!(line_in_view(&line(490.0, 100.0, 200.0), origin, visible));
    }
}
