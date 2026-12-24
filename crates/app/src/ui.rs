//! Drawing code: the top bar, the track rows and the step grid.
//!
//! These functions only draw and report what the user did. Changes to the
//! cells go through [`Model`] methods, which keeps the rules in one place.

use std::sync::Arc;

use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, CursorIcon, DragValue, EventFilter, FontId, Layout,
    Pos2, Rect, RichText, Role, ScrollArea, Sense, Shape, Stroke, StrokeKind, TextEdit, TextStyle,
    Theme, WidgetInfo,
};
use syzygy_audio::MAX_TRACKS;
use syzygy_engine::{Instrument, Step, StepDuration, Tempo};
use syzygy_export::{Piece, Role as Mark, Sheet, look};

use crate::menu::MenuAction;
use crate::reorder::{self, Extent};
use syzygy::instrument::shelf::Shelf;
use syzygy::instrument::{MadeInstrument, TrackInstrument};
use syzygy::maker::instrument_maker;
use syzygy::model::{
    BPM_RANGE, EqChoice, MAX_CELL_LEN, Model, OverviewCache, OverviewState, Position, RowId,
    SoundChoice, StepChoice, StripChoice, TUPLET_RANGE, TrackRow, playhead_step, step_beats,
};
use syzygy::theme::{self, Paint};
use syzygy::widgets::{instrument_dot, style_sliders};

/// How tall the instrument drop-down gets before it scrolls.
const MENU_HEIGHT: f32 = 420.0;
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
/// Room for "32 strokes over 32 beats" with both draggable numbers.
const TUPLET_WIDTH: f32 = 216.0;

/// The width of the handle that a track is dragged by.
const GRIP_WIDTH: f32 = 16.0;
/// How strongly the card of a track that is being dragged is drawn.
const DRAGGED_OPACITY: f32 = 0.45;
/// How thick the line that shows where a dragged track would land is.
const DROP_LINE_WIDTH: f32 = 3.0;
/// How near to the top or bottom of the list, in points, a dragged handle
/// must be for the list to scroll.
const AUTO_SCROLL_MARGIN: f32 = 40.0;
/// How fast the list scrolls, in points a second, with the handle at the very edge.
const AUTO_SCROLL_SPEED: f32 = 900.0;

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
    /// Give the track an instrument of its own to change.
    MakeInstrument,
    /// The instrument that somebody made is like this now.
    EditInstrument(MadeInstrument),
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
    /// How far the middle of the card is below the pointer where the handle
    /// was grabbed; zero when it is not held.
    grab: f32,
    /// A change for the model, if the user made one.
    edit: Option<RowEdit>,
    /// What this row asks the app for, if anything.
    request: Option<Request>,
}

/// What the user asked for that the app has to do, since it is about files.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// Load a WAV file for the track in this place.
    LoadSound(usize),
    /// Keep this instrument with the user's own.
    Keep(Arc<MadeInstrument>),
    /// Take the one of this name off the user's own.
    Forget(Arc<MadeInstrument>),
}

/// The instruments to choose from besides the kit.
struct Choices<'a> {
    /// Those that the pattern uses.
    pattern: Vec<Arc<MadeInstrument>>,
    /// Those that any pattern can use.
    shelf: &'a Shelf,
}

impl Choices<'_> {
    /// The lists to show, each with its title. An instrument is in the first
    /// one that has it.
    fn lists(&self) -> [(&'static str, Vec<&Arc<MadeInstrument>>); 3] {
        let mut seen: Vec<&Arc<MadeInstrument>> = Vec::new();
        let sources = [
            ("In this pattern", self.pattern.as_slice()),
            ("My instruments", self.shelf.own()),
            ("More instruments", self.shelf.shipped()),
        ];
        sources.map(|(title, source)| {
            let known = seen.len();
            seen.extend(
                source
                    .iter()
                    .filter(|made| {
                        let known = seen.get(..known).unwrap_or_default();
                        !known.contains(made)
                    })
                    .collect::<Vec<_>>(),
            );
            (title, seen.get(known..).unwrap_or_default().to_vec())
        })
    }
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
///
/// A text too long for the line is cut off with "…" rather than wrapped, so it
/// cannot push the rest of the window down. The whole text shows on hover.
fn chip(ui: &mut egui::Ui, theme: Theme, warn: bool, text: &str) {
    let colours = theme::palette(theme);
    theme::chip_frame(theme, warn).show(ui, |ui| {
        let mut shown = RichText::new(text);
        if warn {
            shown = shown.color(colours.warn);
        }
        ui.add(egui::Label::new(shown).truncate());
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
    style_sliders(ui, theme, accent);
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

/// Draws one row per track, the "Add track" button and the overview.
///
/// `position` is the playback position in beats while playing, `None` otherwise.
/// `shelf` has the instruments that can be chosen besides the kit. Returns what
/// the app has to do, if the user asked for something that is about files.
pub fn track_list(
    ui: &mut egui::Ui,
    model: &mut Model,
    shelf: &Shelf,
    position: Option<Position>,
    overview: &mut OverviewCache,
) -> Option<Request> {
    egui::CentralPanel::default()
        .frame(egui::Frame::new())
        .show(ui, |ui| {
            ScrollArea::vertical()
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = theme::GRID;
                    let mut pending = None;
                    let mut request = None;
                    let choices = Choices {
                        pattern: model.made_instruments(),
                        shelf,
                    };
                    let mut cards = Vec::with_capacity(model.rows.len());
                    let mut grips = Vec::with_capacity(model.rows.len());
                    let mut grabs = Vec::with_capacity(model.rows.len());
                    let master_bpm = model.bpm;
                    let count = model.rows.len();
                    for (index, row) in model.rows.iter_mut().enumerate() {
                        let playhead =
                            position.map(|position| playhead_step(position.of_track(index), row));
                        let output =
                            row_ui(ui, (index, count), row, &choices, master_bpm, playhead);
                        request = output.request.or(request);
                        cards.push(output.card);
                        grips.push(output.grip);
                        grabs.push(output.grab);
                        pending = output.edit.map(|edit| (index, edit)).or(pending);
                    }
                    let drag = drag_of(ui.ctx(), &grips, &cards, &grabs);
                    if let Some(drag) = drag.filter(|drag| !drag.dropped) {
                        let half_gap = theme::GRID / 2.0;
                        if let Some(y) = reorder::drop_line(&cards, drag.from, drag.to, half_gap) {
                            paint_drop_line(ui, y);
                        }
                    }
                    // At most one change is made to the model in a frame.
                    pending = drag
                        .filter(|drag| drag.dropped)
                        .map(|drag| (drag.from, RowEdit::MoveTo(drag.to)))
                        .or(pending);
                    if let Some((index, edit)) = pending {
                        apply(model, shelf, index, edit);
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
                    overview_panel(ui, overview, model, position.map(|position| position.beats));
                    ui.add_space(theme::GRID);
                    if let Some(drag) = drag.filter(|drag| !drag.dropped) {
                        scroll_towards(ui, drag.pointer, &cards);
                    }
                    request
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
    /// The height of the pointer.
    pointer: f32,
}

/// The drag in progress or just ended, from what every handle did and where the cards are.
///
/// `grabs` say, for each card, how far its middle is below the pointer where
/// its handle was grabbed, so the card is moved as if held at that point.
/// `None` when no handle is held, or when the pointer is not known.
fn drag_of(ctx: &egui::Context, grips: &[Grip], cards: &[Extent], grabs: &[f32]) -> Option<Drag> {
    let from = grips.iter().position(|grip| *grip != Grip::Resting)?;
    let pointer = ctx.input(|input| input.pointer.interact_pos())?.y;
    let grab = grabs.get(from).copied().unwrap_or_default();
    Some(Drag {
        from,
        to: reorder::landing(cards, from, pointer + grab),
        dropped: grips.get(from) == Some(&Grip::Dropped),
        pointer,
    })
}

/// Draws the line that shows, at height `y`, where a dragged track would land.
///
/// The line is kept inside the list's visible area, so that it can be seen
/// when the track would land first or last.
fn paint_drop_line(ui: &egui::Ui, y: f32) {
    let colour = theme::palette(theme::theme_of(ui)).accent;
    let span = ui
        .max_rect()
        .shrink2(egui::vec2(f32::from(theme::SIDE_MARGIN), 0.0))
        .x_range();
    let view = ui.clip_rect();
    let lowest = view.top() + DROP_LINE_WIDTH / 2.0;
    let highest = (view.bottom() - DROP_LINE_WIDTH / 2.0).max(lowest);
    ui.painter().hline(
        span,
        y.clamp(lowest, highest),
        Stroke::new(DROP_LINE_WIDTH, colour),
    );
}

/// Scrolls the list while a dragged handle is near its top or bottom edge, the
/// faster the nearer the edge, as long as a card is cut off that way: there is
/// no use in scrolling to what is below the last card or above the first.
/// Asks for another frame so that it goes on when the pointer is held still.
///
/// Call it when the cards have been drawn, so that their extents are known.
fn scroll_towards(ui: &egui::Ui, pointer: f32, cards: &[Extent]) {
    let view = ui.clip_rect();
    let first = cards.first().map_or(view.top(), |card| card.top);
    let last = cards
        .last()
        .map_or(view.bottom(), |card| card.bottom + theme::GRID);
    let reach = |depth: f32, room: f32| {
        if room > 0.0 {
            (depth / AUTO_SCROLL_MARGIN).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let up = reach(
        view.top() + AUTO_SCROLL_MARGIN - pointer,
        view.top() - first,
    );
    let down = reach(
        pointer - (view.bottom() - AUTO_SCROLL_MARGIN),
        last - view.bottom(),
    );
    if up > 0.0 || down > 0.0 {
        let seconds = ui.input(|input| input.stable_dt).min(0.1);
        // A positive delta shows more of what is above.
        let delta = egui::vec2(0.0, (up - down) * AUTO_SCROLL_SPEED * seconds);
        ui.scroll_with_delta_animation(delta, egui::style::ScrollAnimation::none());
        ui.ctx().request_repaint();
    }
}

/// Draws the overview below the rows, or says why there is none.
///
/// The picture is painted from the [`Sheet`] that the SVG file is written
/// from, only moved to where the panel is. A screen reader cannot see it, so
/// the heading of the panel says in words what it shows. `beat` is the
/// playback position in master beats while playing.
fn overview_panel(ui: &mut egui::Ui, cache: &mut OverviewCache, model: &Model, beat: Option<f64>) {
    let theme = theme::theme_of(ui);
    let summary = cache.state().summary();
    glass_card(ui, theme, |ui| {
        if matches!(cache.state(), OverviewState::Shown(_)) {
            // The picture has its own lines; an indent line beside it would be one too many.
            ui.visuals_mut().indent_has_left_vline = false;
            egui::CollapsingHeader::new(RichText::new(summary).strong())
                .id_salt("overview")
                .default_open(true)
                .show(ui, |ui| {
                    let width = ui.available_width();
                    // The panel only gets here when there is an overview, and so a sheet.
                    // (Not an `if let`: its else would be a line that no test can reach.)
                    cache
                        .sheet(width)
                        .into_iter()
                        .for_each(|sheet| paint_overview(ui, sheet, model, beat));
                });
        } else {
            ui.label(RichText::new(summary).small().weak());
        }
    });
}

/// Paints `sheet` where the next free space is. Only the lines in view are painted.
fn paint_overview(ui: &mut egui::Ui, sheet: &Sheet, model: &Model, beat: Option<f64>) {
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
    if let Some(head) = beat.and_then(|beat| sheet.playhead(beat)) {
        let x = origin.x + head.x;
        let span = origin.y + head.top..=origin.y + head.bottom;
        painter.vline(x, span, theme::playhead_ring(theme));
    }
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
fn apply(model: &mut Model, shelf: &Shelf, row: usize, edit: RowEdit) {
    match edit {
        RowEdit::MakeInstrument => model.make_instrument(row, &|name| shelf.has(name)),
        RowEdit::EditInstrument(made) => model.edit_instrument(row, made),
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
/// Everything in the row is named for the row, not for its place, so that
/// what egui keeps for a widget (the cursor and undo history of the notation
/// field, say) stays with its track when the track moves. While the row's
/// handle is being dragged the whole card is drawn faintly.
fn row_ui(
    ui: &mut egui::Ui,
    (index, count): (usize, usize),
    row: &mut TrackRow,
    choices: &Choices<'_>,
    master_bpm: Tempo,
    playhead: Option<usize>,
) -> RowOutput {
    let mut edit = None;
    let mut request = None;
    let mut grip = Grip::Resting;
    let theme = theme::theme_of(ui);
    let accent = theme::instrument_accent(&row.instrument, theme);
    let builder = egui::UiBuilder::new().scope_id(egui::Id::NULL.with(("row", row.id)));
    let card = ui.scope_builder(builder, |ui| {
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
            // in the room that is left, with a gap before the volume slider.
            ui.horizontal_top(|ui| {
                let line = ui.available_rect_before_wrap();
                let controls_width = (line.width() - ROW_TOOLS_WIDTH - theme::GRID).max(0.0);
                let controls = ui
                    .allocate_ui_with_layout(
                        egui::vec2(controls_width, 0.0),
                        Layout::left_to_right(Align::Center).with_main_wrap(true),
                        |ui| row_controls(ui, theme, (index, count), row, choices, master_bpm),
                    )
                    .inner;
                grip = controls.grip;
                edit = controls.edit;
                request = controls.request;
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
            if let Some(made) = row.instrument.made()
                && is_maker_open(ui.ctx(), row.id)
            {
                match maker_section(ui, index, row, made, choices.shelf) {
                    Some(MakerOutput::Edit(made)) => edit = Some(RowEdit::EditInstrument(made)),
                    Some(MakerOutput::Ask(asked)) => request = Some(asked),
                    None => {}
                }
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
    let card = Extent {
        top: rect.top(),
        bottom: rect.bottom(),
    };
    RowOutput {
        card,
        grip,
        grab: grab_of(ui, row.id, grip, card),
        edit,
        request,
    }
}

/// What the wrapped controls at the left of a row say after one frame.
struct RowControls {
    /// What is being done with the row's handle.
    grip: Grip,
    /// A change for the model, if the user made one.
    edit: Option<RowEdit>,
    /// What this row asks the app for, if anything.
    request: Option<Request>,
}

/// The controls of a row from its handle to its notation field, in the order
/// they are drawn. If more than one is used in a frame the last one counts.
fn row_controls(
    ui: &mut egui::Ui,
    theme: Theme,
    (index, count): (usize, usize),
    row: &mut TrackRow,
    choices: &Choices<'_>,
    master_bpm: Tempo,
) -> RowControls {
    let handle = grip_handle(ui, theme, index, count, row.id);
    let mut controls = RowControls {
        grip: handle.grip,
        edit: handle.key_move.map(RowEdit::MoveTo),
        request: None,
    };
    instrument_dot(ui, theme, &row.instrument);
    if instrument_picker(ui, index, row, choices) {
        controls.edit = Some(RowEdit::MakeInstrument);
    }
    match sound_picker(ui, index, row) {
        Some(SoundPick::Choose(sound)) => controls.edit = Some(RowEdit::SetSound(sound)),
        Some(SoundPick::LoadFile) => controls.request = Some(Request::LoadSound(index)),
        None => {}
    }
    step_picker(ui, index, row);
    if let Some(tempo_edit) = own_tempo_controls(ui, index, row.own_bpm, master_bpm) {
        controls.edit = Some(tempo_edit);
    }
    if let Some(length) = length_buttons(ui, index, row.cell.len().get()) {
        controls.edit = Some(RowEdit::SetLength(length));
    }
    if let Some(text) = notation_field(ui, index, row) {
        controls.edit = Some(RowEdit::SetNotation(text));
    }
    controls
}

/// The notation text field. Says the new text if it was edited.
///
/// Its id is the row's, so the cursor and the undo history stay with the track.
fn notation_field(ui: &mut egui::Ui, index: usize, row: &TrackRow) -> Option<String> {
    let mut draft = row.notation.clone();
    let response = ui.add(
        TextEdit::singleline(&mut draft)
            .id(egui::Id::NULL.with(("notation", row.id)))
            .font(TextStyle::Monospace)
            .desired_width(128.0),
    );
    let changed = response.changed();
    response.accessible_name(format!("Track {} notation", index + 1));
    changed.then_some(draft)
}

/// How far the middle of a row's card is below the pointer where its handle
/// was grabbed, so that a dragged card can be placed as if held there.
///
/// Worked out on the first frame of a drag and kept, in egui's temporary
/// memory under the handle's id, until the drag has ended.
fn grab_of(ui: &egui::Ui, row: RowId, grip: Grip, card: Extent) -> f32 {
    let id = grip_id(row);
    let kept = ui.data(|data| data.get_temp::<f32>(id));
    if grip == Grip::Held {
        return kept.unwrap_or_else(|| {
            let pressed = ui.input(|input| input.pointer.press_origin().map(|at| at.y));
            let grab = pressed.map_or(0.0, |y| card.middle() - y);
            ui.data_mut(|data| data.insert_temp(id, grab));
            grab
        });
    }
    if kept.is_some() {
        ui.data_mut(|data| data.remove_temp::<f32>(id));
    }
    kept.unwrap_or_default()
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
/// With the keyboard on it, the arrow keys up and down move the row one place
/// among the `count` rows, but not past either end and not while it is being
/// dragged. Starting a drag puts the keyboard on the
/// handle, so that it does not stay in a text field that is somewhere else
/// after the move, and the end of the drag takes it off again, so that the
/// shortcuts of the window work. The handle is named for the row, so the
/// keyboard stays with the track when it moves.
fn grip_handle(
    ui: &mut egui::Ui,
    theme: Theme,
    index: usize,
    count: usize,
    row: RowId,
) -> GripOutput {
    let id = grip_id(row);
    let (_, rect) = ui.allocate_space(egui::vec2(GRIP_WIDTH, theme::CONTROL_HEIGHT));
    let response = ui.interact(rect, id, Sense::drag());
    let label = format!("Track {} handle", index + 1);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
    // The tooltip is also what a screen reader is told about the handle.
    let response = response
        .on_hover_text("Drag to reorder, or use the up and down arrow keys")
        .on_hover_cursor(CursorIcon::Grab);
    if response.drag_started() {
        response.request_focus();
        // What an earlier drag left behind, say because its row was removed
        // while held, is not about this one: see `grab_of`.
        ui.data_mut(|data| data.remove_temp::<f32>(id));
    }
    // When it is over, the keyboard is nobody's, so that Space plays again.
    if response.drag_stopped() {
        response.surrender_focus();
    }
    // After a move by the keys, the handle is where the row went: show it.
    let reveal = id.with("reveal");
    if ui
        .data_mut(|data| data.remove_temp::<bool>(reveal))
        .unwrap_or(false)
    {
        response.scroll_to_me(None);
    }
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
    // While the handle is being dragged the keys are taken and ignored, so that
    // a move by the keys cannot be made under a drag that may still be cancelled.
    let dragging = response.dragged();
    let pressed = |key| {
        response.has_focus()
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key))
            && !dragging
    };
    let place = if pressed(egui::Key::ArrowUp) {
        index.saturating_sub(1)
    } else if pressed(egui::Key::ArrowDown) {
        (index + 1).min(count.saturating_sub(1))
    } else {
        index
    };
    if place != index {
        ui.data_mut(|data| data.insert_temp(reveal, true));
        ui.ctx().request_repaint();
    }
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

/// What names the open or closed instrument section of a row for egui.
fn maker_id(row: RowId) -> egui::Id {
    egui::Id::NULL.with(("instrument maker", row))
}

/// Whether the section that the instrument of `row` is changed in is open.
fn is_maker_open(ctx: &egui::Context, row: RowId) -> bool {
    ctx.data(|data| data.get_temp::<bool>(maker_id(row)))
        .unwrap_or(false)
}

/// Opens or closes the section that the instrument of `row` is changed in. An
/// instrument of the kit has none.
pub fn open_maker(ctx: &egui::Context, row: RowId, open: bool) {
    ctx.data_mut(|data| data.insert_temp(maker_id(row), open));
}

/// The instrument drop-down: the kit, the instruments that somebody made, and
/// what can be done to have another one. Returns whether the track is to get an
/// instrument of its own.
fn instrument_picker(
    ui: &mut egui::Ui,
    index: usize,
    row: &mut TrackRow,
    choices: &Choices<'_>,
) -> bool {
    let mut make = false;
    let combo = ComboBox::from_id_salt(("instrument", row.id))
        .selected_text(row.instrument.name())
        .width(98.0)
        .height(MENU_HEIGHT)
        .show_ui(ui, |ui| {
            let mut chosen: Option<TrackInstrument> = None;
            for instrument in Instrument::ALL {
                let selected = row.instrument == instrument;
                if ui.selectable_label(selected, instrument.name()).clicked() {
                    chosen = Some(instrument.into());
                }
            }
            for (title, list) in choices.lists() {
                if !list.is_empty() {
                    ui.separator();
                    ui.label(RichText::new(title).small().weak());
                }
                for made in list {
                    let selected = row.instrument.made() == Some(made);
                    if ui.selectable_label(selected, made.name.as_str()).clicked() {
                        chosen = Some(Arc::clone(made).into());
                    }
                }
            }
            if let Some(chosen) = chosen {
                row.set_instrument(chosen);
            }
            ui.separator();
            if let Some(made) = row.instrument.made()
                && ui
                    .selectable_label(false, format!("Change {}…", made.name))
                    .clicked()
            {
                open_maker(ui.ctx(), row.id, true);
            }
            if ui.selectable_label(false, "Make an instrument…").clicked() {
                open_maker(ui.ctx(), row.id, true);
                make = true;
            }
        });
    combo
        .response
        .accessible_name(format!("Track {} instrument", index + 1));
    make
}

/// What the user did in the section of a made instrument.
enum MakerOutput {
    /// The instrument is like this now.
    Edit(MadeInstrument),
    /// The app has to do something.
    Ask(Request),
}

/// The section of a row that its instrument is changed in, below the controls.
fn maker_section(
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

/// The sound drop-down: the built-in sounds, the loaded file if any, and "Load WAV…".
fn sound_picker(ui: &mut egui::Ui, index: usize, row: &TrackRow) -> Option<SoundPick> {
    let mut edit = None;
    let combo = ComboBox::from_id_salt(("sound", row.id))
        .selected_text(row.sound_label())
        .width(100.0)
        .show_ui(ui, |ui| {
            for (variant, name) in row.instrument.sound_names().into_iter().enumerate() {
                let selected = row.sound == SoundChoice::Builtin(variant);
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
        // Keep the phrase together: all of it goes to the next line, or none.
        if ui.available_size_before_wrap().x < TUPLET_WIDTH {
            ui.end_row();
        }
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
                        (&row.instrument).into(),
                        is_playhead,
                    );
                }
            });
        });
    edit
}

/// Draws one step tile: a rounded square in the instrument's colour, its symbol
/// in the middle and, for the step being played, a bright ring with a glow.
fn paint_step(ui: &egui::Ui, rect: egui::Rect, step: Step, paint: Paint, is_playhead: bool) {
    let theme = theme::theme_of(ui);
    let look = theme::step_look(theme, paint, step);
    let painter = ui.painter();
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
    use syzygy::instrument::shelf::Shelf;

    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    use syzygy::model::{Model, OverviewCache};

    use super::{AUTO_SCROLL_MARGIN, DROP_LINE_WIDTH, Rect, grip_id, track_list};
    use crate::theme;

    /// What the track list is given.
    struct Panel {
        model: Model,
        overview: OverviewCache,
    }

    /// A harness of `height` points that draws a list of four tracks.
    fn panel(height: f32) -> Harness<'static, Panel> {
        let model = crate::fixtures::four_tracks();
        let overview = OverviewCache::of(&model);
        let panel = Panel { model, overview };
        let harness = Harness::builder()
            .with_size(egui::vec2(1000.0, height))
            .build_ui_state(
                |ui, panel: &mut Panel| {
                    track_list(
                        ui,
                        &mut panel.model,
                        &Shelf::default(),
                        None,
                        &mut panel.overview,
                    );
                },
                panel,
            );
        theme::install(&harness.ctx);
        harness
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

    /// The notation texts of the rows, top to bottom.
    fn notations(harness: &Harness<'static, Panel>) -> Vec<String> {
        harness
            .state()
            .model
            .rows
            .iter()
            .map(|row| row.notation.clone())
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

    /// Adds tracks until there are `count`.
    fn grow(harness: &mut Harness<'static, Panel>, count: usize) {
        while harness.state().model.rows.len() < count {
            harness.state_mut().model.add_row();
        }
        harness.run();
    }

    /// Every shape of the last frame, with the clip rectangle it is drawn in.
    fn shapes(harness: &Harness<'static, Panel>) -> Vec<(egui::Shape, Rect)> {
        fn flatten(shape: &egui::Shape, clip: Rect, found: &mut Vec<(egui::Shape, Rect)>) {
            match shape {
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        flatten(shape, clip, found);
                    }
                }
                other => found.push((other.clone(), clip)),
            }
        }
        let mut found = Vec::new();
        for clipped in &harness.output().shapes {
            flatten(&clipped.shape, clipped.clip_rect, &mut found);
        }
        found
    }

    /// A line the last frame painted, and the rectangle it was clipped to.
    struct Line {
        from: egui::Pos2,
        to: egui::Pos2,
        clip: Rect,
    }

    impl Line {
        /// Whether the whole line, as thick as it is, is inside what is shown.
        fn is_visible(&self) -> bool {
            let half = DROP_LINE_WIDTH / 2.0;
            let y = self.from.y;
            self.clip.top() <= y - half
                && y + half <= self.clip.bottom()
                && self.clip.x_range().contains(self.from.x)
                && self.clip.x_range().contains(self.to.x)
        }
    }

    /// The lines that show where a dragged track would land: level, as thick as
    /// that line is and in the accent colour.
    fn drop_lines(harness: &Harness<'static, Panel>) -> Vec<Line> {
        let accent = theme::palette(harness.ctx.theme()).accent;
        shapes(harness)
            .into_iter()
            .filter_map(|(shape, clip)| match shape {
                egui::Shape::LineSegment {
                    points: [from, to],
                    stroke,
                } if stroke.width.to_bits() == DROP_LINE_WIDTH.to_bits()
                    && stroke.color == accent
                    && from.y.to_bits() == to.y.to_bits() =>
                {
                    Some(Line { from, to, clip })
                }
                _ => None,
            })
            .collect()
    }

    /// The one line that shows the landing place; an error if there is none, and a failure if more.
    fn the_drop_line(harness: &Harness<'static, Panel>) -> Result<Line, Box<dyn Error>> {
        let mut lines = drop_lines(harness);
        let line = lines.pop().ok_or("no line")?;
        assert!(lines.is_empty(), "more than one line");
        Ok(line)
    }

    /// The cards of the first `count` rows as painted, from the top down.
    fn cards(harness: &Harness<'static, Panel>, count: usize) -> Vec<Rect> {
        let mut found: Vec<Rect> = shapes(harness)
            .into_iter()
            .filter_map(|(shape, _)| match shape {
                egui::Shape::Rect(rect)
                    if rect.corner_radius == egui::CornerRadius::same(theme::CARD_RADIUS)
                        && rect.blur_width <= 0.0
                        && rect.fill.a() > 0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect();
        found.sort_by(|a, b| a.top().total_cmp(&b.top()));
        found.truncate(count);
        found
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

    /// Lets go of the button at `at`, in one frame, and does not draw another.
    fn release(harness: &mut Harness<'static, Panel>, at: egui::Pos2) {
        harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
    }

    #[test]
    fn dragging_a_handle_onto_another_handle_puts_the_row_in_that_place() {
        let mut harness = panel(900.0);
        harness.run();
        let before = ids(&harness);
        // The cards are of one height and the handles are at one place in them.
        // So the middle of the dragged card lands on the middle of the fourth.
        let target = handle(&harness, 4);
        drag_between(&mut harness, 1, target);
        // Nothing moves until the button is let go.
        assert_eq!(ids(&harness), before);
        harness.drop_at(target);
        harness.run();
        assert_eq!(ids(&harness), picked(&before, &[1, 2, 3, 0]));
        harness.get_by_label("Track 4 handle");
    }

    #[test]
    fn dragging_a_handle_up_moves_the_row_before_the_one_it_is_over() {
        let mut harness = panel(900.0);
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
        let mut harness = panel(900.0);
        harness.run();
        let before = ids(&harness);
        let below = handle(&harness, 4) + egui::vec2(0.0, 300.0);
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

    /// Where the drop line is expected when track 1 is dragged onto the handle
    /// of track `to`: next to the card it lands by, half a gap away.
    fn expected_line(harness: &Harness<'static, Panel>, to: usize) -> Result<f32, Box<dyn Error>> {
        let card = *cards(harness, 4).get(to - 1).ok_or("no card")?;
        Ok(card.bottom() + theme::GRID / 2.0)
    }

    #[test]
    fn the_line_is_painted_in_the_gap_below_the_card_the_row_lands_by() -> Result<(), Box<dyn Error>>
    {
        let mut harness = panel(900.0);
        harness.run();
        assert!(drop_lines(&harness).is_empty());
        for to in [2, 3, 4] {
            let target = handle(&harness, to);
            drag_between(&mut harness, 1, target);
            let line = the_drop_line(&harness)?;
            let expected = expected_line(&harness, to)?;
            assert!(
                (line.from.y - expected).abs() < 1.5,
                "{to}: {} is not {expected}",
                line.from.y
            );
            // It spans the cards' width, at both ends inside the window.
            assert!(line.to.x - line.from.x > 500.0);
            // The next drag starts from here.
            release(&mut harness, target);
            harness.run();
        }
        Ok(())
    }

    #[test]
    fn dragging_up_paints_the_line_above_the_card_the_row_lands_by() -> Result<(), Box<dyn Error>> {
        let mut harness = panel(900.0);
        harness.run();
        let target = handle(&harness, 2) - egui::vec2(0.0, 20.0);
        drag_between(&mut harness, 4, target);
        let line = the_drop_line(&harness)?;
        let card = *cards(&harness, 4).get(1).ok_or("no card")?;
        assert!((line.from.y - (card.top() - theme::GRID / 2.0)).abs() < 1.5);
        Ok(())
    }

    #[test]
    fn the_line_shows_only_while_a_row_is_dragged_to_another_place() -> Result<(), Box<dyn Error>> {
        let mut harness = panel(900.0);
        harness.run();
        assert!(drop_lines(&harness).is_empty());
        let own_place = handle(&harness, 2);
        drag_between(&mut harness, 2, own_place);
        // Over its own place the row would not move, so there is nothing to show.
        assert!(drop_lines(&harness).is_empty());
        let other = handle(&harness, 4);
        harness.hover_at(other);
        harness.run();
        assert!(the_drop_line(&harness)?.from.y > own_place.y);
        // Back over its own place the line goes again.
        harness.hover_at(own_place);
        harness.run();
        assert!(drop_lines(&harness).is_empty());
        harness.hover_at(other);
        harness.run();
        assert_eq!(drop_lines(&harness).len(), 1);
        // Neither is it drawn in the frame in which the row is let go of, nor after.
        release(&mut harness, other);
        assert!(drop_lines(&harness).is_empty());
        harness.run();
        assert!(drop_lines(&harness).is_empty());
        Ok(())
    }

    #[test]
    fn the_line_can_be_seen_at_the_first_place_in_the_middle_and_at_the_last()
    -> Result<(), Box<dyn Error>> {
        let mut harness = panel(900.0);
        harness.run();
        // The first place: the line would be above the top of the list.
        let top = handle(&harness, 1) - egui::vec2(0.0, 10.0);
        drag_between(&mut harness, 3, top);
        let first = the_drop_line(&harness)?;
        assert!(first.is_visible(), "{:?}", first.from);
        release(&mut harness, top);
        harness.run();
        // A middle place.
        let middle = handle(&harness, 3);
        drag_between(&mut harness, 1, middle);
        assert!(the_drop_line(&harness)?.is_visible());
        release(&mut harness, middle);
        harness.run();
        // The last place, with the window ending right after the last card.
        let last = cards(&harness, 4).last().copied().ok_or("no card")?;
        harness.set_size(egui::vec2(1000.0, last.bottom() + 1.0));
        harness.run();
        let bottom = handle(&harness, 4);
        drag_between(&mut harness, 1, bottom);
        let line = the_drop_line(&harness)?;
        // The place is below what is shown, so the line is kept to its lower edge.
        assert!(last.bottom() + theme::GRID / 2.0 > line.clip.bottom());
        assert!(line.from.y > line.clip.bottom() - 2.0 * DROP_LINE_WIDTH);
        assert!(line.is_visible(), "{:?} in {:?}", line.from, line.clip);
        Ok(())
    }

    #[test]
    fn the_dragged_row_is_drawn_faintly_and_only_while_it_is_held() {
        let mut harness = panel(900.0);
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
        shapes(harness)
            .iter()
            .filter(|(shape, _)| matches!(shape, egui::Shape::Text(text) if text.fallback_color.a() < 255))
            .count()
    }

    #[test]
    fn escape_cancels_a_drag_and_letting_go_afterwards_moves_nothing() {
        let mut harness = panel(900.0);
        harness.run();
        let before = ids(&harness);
        let usual = faint_texts(&harness);
        let target = handle(&harness, 4);
        drag_between(&mut harness, 1, target);
        assert!(the_drop_line(&harness).is_ok());
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(drop_lines(&harness).is_empty());
        assert_eq!(faint_texts(&harness), usual);
        harness.drop_at(target);
        harness.run();
        assert_eq!(ids(&harness), before);
        // The next drag is not cancelled by the one before.
        drag_between(&mut harness, 1, target);
        harness.drop_at(target);
        harness.run();
        assert_eq!(ids(&harness), picked(&before, &[1, 2, 3, 0]));
    }

    /// Puts the keyboard on the handle of track `number`.
    fn focus_handle(harness: &mut Harness<'static, Panel>, number: usize) {
        harness
            .get_by_label(&format!("Track {number} handle"))
            .focus();
        harness.run();
    }

    #[test]
    fn the_handle_is_drawn_as_six_dots_and_rings_itself_while_it_has_the_keyboard() {
        let mut harness = panel(900.0);
        harness.run();
        let area = harness.get_by_label("Track 2 handle").rect();
        let dots = |harness: &Harness<'static, Panel>| {
            shapes(harness)
                .iter()
                .filter(|(shape, _)| {
                    matches!(shape, egui::Shape::Circle(circle) if area.contains(circle.center))
                })
                .count()
        };
        let ring = |harness: &Harness<'static, Panel>| {
            let colour = harness
                .ctx
                .style_of(harness.ctx.theme())
                .visuals
                .selection
                .stroke
                .color;
            shapes(harness)
                .iter()
                .filter(|(shape, _)| {
                    matches!(shape, egui::Shape::Rect(rect)
                    if rect.stroke.color == colour && rect.rect.shrink(1.0).center() == area.center()
                        && rect.rect.width() < area.width())
                })
                .count()
        };
        assert_eq!(dots(&harness), 6);
        assert_eq!(ring(&harness), 0);
        focus_handle(&mut harness, 2);
        assert_eq!(dots(&harness), 6);
        assert_eq!(ring(&harness), 1);
        // Another handle having the keyboard rings that one, not this.
        focus_handle(&mut harness, 3);
        assert_eq!(ring(&harness), 0);
    }

    #[test]
    fn the_handle_says_in_words_that_the_arrow_keys_move_the_row() -> Result<(), Box<dyn Error>> {
        let mut harness = panel(900.0);
        harness.run();
        let node = harness.get_by_label("Track 1 handle");
        let description = node
            .accesskit_node()
            .description()
            .ok_or("no description")?;
        assert!(description.contains("Drag to reorder"), "{description}");
        assert!(description.contains("arrow keys"), "{description}");
        Ok(())
    }

    #[test]
    fn the_arrow_keys_on_a_handle_move_the_row_one_place_and_the_handle_keeps_the_keyboard() {
        let mut harness = panel(900.0);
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
        let mut harness = panel(900.0);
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
        let mut harness = panel(900.0);
        harness.run();
        let before = ids(&harness);
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
        assert_eq!(ids(&harness), before);
    }

    #[test]
    fn a_row_moved_far_down_by_the_keys_is_kept_in_view() -> Result<(), Box<dyn Error>> {
        let mut harness = panel(300.0);
        grow(&mut harness, 10);
        let window = 300.0;
        assert!(harness.get_by_label("Track 9 handle").rect().top() > window);
        let moved = harness.state().model.rows.first().ok_or("no row")?.id;
        focus_handle(&mut harness, 1);
        for _ in 0..8 {
            harness.key_press(egui::Key::ArrowDown);
            harness.run_steps(40);
        }
        // The first track is the ninth now, and its handle is in the window.
        assert_eq!(
            harness.state().model.rows.get(8).map(|row| row.id),
            Some(moved)
        );
        let rect = harness.get_by_label("Track 9 handle").rect();
        assert!(rect.top() >= 0.0 && rect.bottom() <= window, "{rect:?}");
        assert!(harness.get_by_label("Track 9 handle").is_focused());
        Ok(())
    }

    // ---- rows that are not alike ---------------------------------------------------

    /// A panel whose second row has its equalizer open, so it is taller than the others.
    fn with_tall_second_row() -> Harness<'static, Panel> {
        let mut harness = panel(1200.0);
        harness.run();
        harness.get_by_label("Track 2 equalizer").click();
        harness.run();
        harness
    }

    /// The distance between the middles of the cards of tracks `upper` and `upper + 1`,
    /// worked out from where their handles are: a handle is at the same place in
    /// every card, so the distance from one to the next is the card and a gap.
    fn between_middles(harness: &Harness<'static, Panel>, upper: usize) -> f32 {
        let at = |number| handle(harness, number).y;
        (at(upper + 1) - at(upper) + at(upper + 2) - at(upper + 1)) / 2.0
    }

    /// Drags track `from` by `by` points, down if positive, lets go, and says
    /// the new order as the places the tracks were in before.
    fn dragged_by(from: usize, by: f32) -> Vec<usize> {
        let mut harness = with_tall_second_row();
        let before = ids(&harness);
        let target = handle(&harness, from) + egui::vec2(0.0, by);
        drag_between(&mut harness, from, target);
        harness.drop_at(target);
        harness.run();
        ids(&harness)
            .iter()
            .filter_map(|id| before.iter().position(|was| was == id))
            .collect()
    }

    #[test]
    fn passing_a_neighbour_takes_the_same_travel_down_as_up_whatever_the_heights() {
        let harness = with_tall_second_row();
        let pitch = |number: usize| handle(&harness, number + 1).y - handle(&harness, number).y;
        // The tall row really is taller than the first.
        assert!(pitch(2) > pitch(1) + 20.0, "{} {}", pitch(1), pitch(2));
        let (first, second) = (between_middles(&harness, 1), between_middles(&harness, 2));
        // Track 1 down past the tall track 2, and track 2 up past track 1: one distance.
        assert_eq!(dragged_by(1, first - 3.0), [0, 1, 2, 3]);
        assert_eq!(dragged_by(1, first + 3.0), [1, 0, 2, 3]);
        assert_eq!(dragged_by(2, -(first - 3.0)), [0, 1, 2, 3]);
        assert_eq!(dragged_by(2, -(first + 3.0)), [1, 0, 2, 3]);
        // Track 2 down past track 3, and track 3 up past track 2: the other distance.
        assert_eq!(dragged_by(2, second - 3.0), [0, 1, 2, 3]);
        assert_eq!(dragged_by(2, second + 3.0), [0, 2, 1, 3]);
        assert_eq!(dragged_by(3, -(second - 3.0)), [0, 1, 2, 3]);
        assert_eq!(dragged_by(3, -(second + 3.0)), [0, 2, 1, 3]);
    }

    // ---- the keyboard and the text fields ---------------------------------------

    /// The id the notation field of the track with this name is kept under.
    fn notation_id(row: syzygy::model::RowId) -> egui::Id {
        egui::Id::NULL.with(("notation", row))
    }

    #[test]
    fn a_moved_tracks_text_field_does_not_lend_its_undo_to_the_one_that_took_its_place() {
        let mut harness = panel(900.0);
        harness.run();
        let before = notations(&harness);
        harness.get_by_label("Track 1 notation").click();
        harness.run();
        harness.get_by_label("Track 1 notation").type_text(".");
        harness.run();
        let typed = notations(&harness);
        assert_ne!(typed.first(), before.first());
        // The first track goes down one place; the second is the first now.
        harness.state_mut().model.move_row(0, 1);
        harness.run();
        harness.get_by_label("Track 1 notation").click();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.run();
        let after = notations(&harness);
        assert_eq!(after.first(), before.get(1), "the other track was changed");
        assert_eq!(after.get(1), typed.first(), "the moved track was changed");
    }

    #[test]
    fn a_field_being_edited_keeps_its_text_and_caret_with_its_track_when_it_moves()
    -> Result<(), Box<dyn Error>> {
        let mut harness = panel(900.0);
        harness.run();
        harness.get_by_label("Track 1 notation").click();
        harness.run();
        harness.get_by_label("Track 1 notation").type_text("..");
        harness.run();
        let id = notation_id(harness.state().model.rows.first().ok_or("no row")?.id);
        let caret = egui::TextEdit::load_state(&harness.ctx, id)
            .and_then(|state| state.cursor.char_range())
            .ok_or("no caret")?;
        let typed = notations(&harness).first().cloned().ok_or("no text")?;
        harness.state_mut().model.move_row(0, 1);
        harness.run();
        let field = harness.get_by_label("Track 2 notation");
        assert!(field.is_focused(), "the keyboard did not follow the track");
        assert_eq!(field.value().as_deref(), Some(typed.as_str()));
        let now = egui::TextEdit::load_state(&harness.ctx, id)
            .and_then(|state| state.cursor.char_range())
            .ok_or("no caret after the move")?;
        assert_eq!(now, caret);
        Ok(())
    }

    #[test]
    fn every_control_of_a_row_keeps_the_keyboard_with_its_track_when_the_track_moves() {
        let mut harness = panel(900.0);
        harness.run();
        // These are named by what egui counts, not by anything of ours, unless the row is named.
        for control in [
            "own tempo",
            "shorter cell",
            "longer cell",
            "mute",
            "equalizer",
        ] {
            let label = |number: usize| format!("Track {number} {control}");
            harness.get_by_label(&label(1)).focus();
            harness.run();
            harness.state_mut().model.move_row(0, 1);
            harness.run();
            assert!(harness.get_by_label(&label(2)).is_focused(), "{control}");
            assert!(!harness.get_by_label(&label(1)).is_focused(), "{control}");
            harness.state_mut().model.move_row(1, 0);
            harness.run();
        }
    }

    // ---- scrolling while dragging -----------------------------------------------

    /// How many frames the list is held at the edge of a window of 300 points
    /// in the tests below.
    const WINDOW: f32 = 300.0;

    #[test]
    fn holding_a_handle_at_the_bottom_edge_scrolls_the_list_to_places_that_were_out_of_view()
    -> Result<(), Box<dyn Error>> {
        let mut harness = panel(WINDOW);
        grow(&mut harness, 10);
        let in_view_at_first = (1..=10)
            .filter(|number| {
                harness
                    .get_by_label(&format!("Track {number} handle"))
                    .rect()
                    .bottom()
                    <= WINDOW
            })
            .count();
        assert!(in_view_at_first < 5, "{in_view_at_first}");
        let moved = *ids(&harness).first().ok_or("no row")?;
        let start = handle(&harness, 1);
        let second_at_first = handle(&harness, 2).y;
        harness.hover_at(start);
        harness.step();
        harness.drag_at(start);
        harness.step();
        harness.hover_at(start + egui::vec2(0.0, 30.0));
        harness.step();
        // Nothing scrolls while the handle is far from the edge.
        harness.run_steps(5);
        assert!((handle(&harness, 2).y - second_at_first).abs() < 1.0);
        // The pointer is held still at the bottom edge; the list goes on its own.
        let edge = egui::pos2(start.x, WINDOW - 4.0);
        harness.hover_at(edge);
        harness.step();
        let mut offsets = Vec::new();
        for _ in 0..6 {
            harness.step();
            offsets.push(handle(&harness, 2).y);
        }
        assert!(
            offsets
                .windows(2)
                .all(|pair| matches!(pair, [before, after] if *after < *before - 1.0)),
            "{offsets:?}"
        );
        // A row that was out of view at the start is within reach now.
        let reachable = |harness: &Harness<'static, Panel>| {
            ((in_view_at_first + 1)..=10)
                .map(|number| (number, handle(harness, number)))
                .find(|(_, at)| at.y > 40.0 && at.y < WINDOW - 60.0)
        };
        assert!(handle(&harness, 2).y < second_at_first - 100.0);
        let (_, target) = reachable(&harness).ok_or("no row came within reach")?;
        harness.hover_at(target);
        harness.run_steps(3);
        harness.drop_at(target);
        harness.run();
        let place = ids(&harness)
            .iter()
            .position(|id| *id == moved)
            .ok_or("the track is gone")?;
        assert!(place >= in_view_at_first, "{place}");
        Ok(())
    }

    #[test]
    fn holding_a_handle_at_the_top_edge_scrolls_back_up() {
        let mut harness = panel(WINDOW);
        grow(&mut harness, 10);
        harness.get_by_label("Track 6 handle").scroll_to_me();
        harness.run_steps(40);
        let scrolled = handle(&harness, 6).y;
        let start = handle(&harness, 6);
        harness.hover_at(start);
        harness.step();
        harness.drag_at(start);
        harness.step();
        harness.hover_at(start + egui::vec2(0.0, -10.0));
        harness.step();
        harness.hover_at(egui::pos2(start.x, 3.0));
        harness.run_steps(40);
        assert!(handle(&harness, 6).y > scrolled + 100.0);
    }

    #[test]
    fn nothing_scrolls_while_every_card_is_in_view_however_long_the_page_is_below()
    -> Result<(), Box<dyn Error>> {
        let mut harness = panel(900.0);
        harness.run();
        // A window that ends a little under the last card, and so cuts the
        // button and the overview below it.
        let last = cards(&harness, 4).last().copied().ok_or("no card")?;
        let height = last.bottom() + 2.0 * theme::GRID + 16.0;
        harness.set_size(egui::vec2(1000.0, height));
        harness.run();
        let below = harness.get_by_label("Add track").rect().bottom();
        assert!(
            below > height - AUTO_SCROLL_MARGIN,
            "the page must go on below"
        );
        let (first_at, last_at) = (handle(&harness, 1), handle(&harness, 4));
        harness.hover_at(first_at);
        harness.step();
        harness.drag_at(first_at);
        harness.step();
        harness.hover_at(first_at + egui::vec2(0.0, 20.0));
        harness.step();
        harness.hover_at(egui::pos2(first_at.x, height - 4.0));
        harness.run_steps(60);
        assert!((handle(&harness, 1).y - first_at.y).abs() < 0.5);
        assert!((handle(&harness, 4).y - last_at.y).abs() < 0.5);
        // The frames that follow are not asked for to scroll.
        assert_ne!(repaint_delay(&harness), Some(std::time::Duration::ZERO));
        Ok(())
    }

    #[test]
    fn scrolling_stops_when_the_last_card_is_in_view() -> Result<(), Box<dyn Error>> {
        let mut harness = panel(WINDOW);
        grow(&mut harness, 10);
        let start = handle(&harness, 1);
        harness.hover_at(start);
        harness.step();
        harness.drag_at(start);
        harness.step();
        harness.hover_at(start + egui::vec2(0.0, 30.0));
        harness.step();
        harness.hover_at(egui::pos2(start.x, WINDOW - 4.0));
        harness.run_steps(300);
        let at = handle(&harness, 10);
        let last = cards(&harness, 20)
            .into_iter()
            .find(|card| card.contains(at))
            .ok_or("no card")?;
        // The last card is whole in the window: the list went that far and no
        // further than the card, whatever there is below it. (The test's frames
        // are long, so it may go a little over before it stops.)
        assert!(last.top() >= 0.0 && last.bottom() <= WINDOW, "{last:?}");
        Ok(())
    }

    /// Holds the handle of track 1 down on that of track 4, presses `keys`, and says the pointer.
    fn hold_and_press(harness: &mut Harness<'static, Panel>, keys: &[egui::Key]) -> egui::Pos2 {
        let target = handle(harness, 4);
        drag_between(harness, 1, target);
        for key in keys {
            harness.key_press(*key);
            harness.run();
        }
        target
    }

    #[test]
    fn the_arrow_keys_do_nothing_while_a_handle_is_dragged() {
        let mut harness = panel(900.0);
        harness.run();
        let before = ids(&harness);
        let target = hold_and_press(&mut harness, &[egui::Key::ArrowDown]);
        assert_eq!(ids(&harness), before);
        // A drop is exactly what the drop says.
        harness.drop_at(target);
        harness.run();
        assert_eq!(ids(&harness), picked(&before, &[1, 2, 3, 0]));
    }

    #[test]
    fn the_arrow_keys_during_a_drag_do_not_survive_the_escape_that_cancels_it() {
        let mut harness = panel(900.0);
        harness.run();
        let before = ids(&harness);
        let target = hold_and_press(&mut harness, &[egui::Key::ArrowDown, egui::Key::Escape]);
        harness.drop_at(target);
        harness.run();
        assert_eq!(ids(&harness), before);
    }

    /// The pause the last frame asked for before the next one, if it asked.
    fn repaint_delay(harness: &Harness<'static, Panel>) -> Option<std::time::Duration> {
        harness
            .output()
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|output| output.repaint_delay)
    }

    #[test]
    fn a_frame_is_asked_for_while_scrolling_and_not_when_the_handle_is_held_elsewhere() {
        let mut harness = panel(WINDOW);
        grow(&mut harness, 10);
        let start = handle(&harness, 1);
        harness.hover_at(start);
        harness.step();
        harness.drag_at(start);
        harness.step();
        harness.hover_at(start + egui::vec2(0.0, 30.0));
        harness.run_steps(8);
        assert_ne!(repaint_delay(&harness), Some(std::time::Duration::ZERO));
        harness.hover_at(egui::pos2(start.x, WINDOW - 4.0));
        harness.step();
        assert_eq!(repaint_delay(&harness), Some(std::time::Duration::ZERO));
    }

    /// Where the handle of track `number` notes that it must be shown after a
    /// move by the keys, and what is noted there now.
    fn reveal_noted(harness: &Harness<'static, Panel>, number: usize) -> Option<bool> {
        let row = harness.state().model.rows.get(number - 1)?.id;
        let id = grip_id(row).with("reveal");
        harness.ctx.data_mut(|data| data.get_temp::<bool>(id))
    }

    /// Puts the keyboard on the handle of track `number` and presses `key` down
    /// for exactly one frame.
    fn key_down_on_handle(harness: &mut Harness<'static, Panel>, number: usize, key: egui::Key) {
        harness
            .get_by_label(&format!("Track {number} handle"))
            .focus();
        harness.run();
        harness.event(egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
    }

    #[test]
    fn arrow_down_on_the_last_handle_asks_for_no_move() {
        let mut harness = panel(900.0);
        harness.run();
        // The note is seen after a key that does move a row...
        key_down_on_handle(&mut harness, 1, egui::Key::ArrowDown);
        assert_eq!(reveal_noted(&harness, 2), Some(true));
        harness.run();
        // ...and is not made for one that has nowhere to move the row to.
        let before = ids(&harness);
        key_down_on_handle(&mut harness, 4, egui::Key::ArrowDown);
        assert_eq!(reveal_noted(&harness, 4), None);
        assert_eq!(ids(&harness), before);
        // The key was the handle's all the same.
        let left = harness
            .ctx
            .input(|input| input.key_pressed(egui::Key::ArrowDown));
        assert!(!left);
    }

    #[test]
    fn a_drag_measures_its_grab_anew_whatever_was_left_from_before() -> Result<(), Box<dyn Error>> {
        let mut harness = panel(900.0);
        harness.run();
        let row = harness.state().model.rows.first().ok_or("no row")?.id;
        let card = cards(&harness, 4).first().copied().ok_or("no card")?;
        let start = handle(&harness, 1);
        harness.hover_at(start);
        harness.step();
        // As left by a drag whose row was removed while it was held.
        harness
            .ctx
            .data_mut(|data| data.insert_temp(grip_id(row), 1000.0_f32));
        harness.drag_at(start);
        harness.step();
        let kept = harness
            .ctx
            .data_mut(|data| data.get_temp::<f32>(grip_id(row)))
            .ok_or("no grab kept")?;
        let expected = card.center().y - start.y;
        assert!(
            (kept - expected).abs() < 0.5,
            "{kept} instead of {expected}"
        );
        Ok(())
    }
}
