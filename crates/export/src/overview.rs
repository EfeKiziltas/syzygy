//! The overview as a picture: where everything goes on the page, and the same
//! page written as an SVG file.
//!
//! [`layout`] is the only place where exact musical time becomes coordinates.
//! It makes a [`Sheet`]: a page size and a flat list of [`Shape`]s, each with a
//! [`Role`] and a rectangle but no colour. [`write_overview_svg`] and the
//! window both draw that one sheet, each in its own colours, so the file and
//! the window cannot disagree about where anything is.

use std::io::Write;
use std::ops::Range;

use syzygy_engine::{Beats, LaneStep, Meeting, Overview, Step};

use crate::error::ExportError;

/// The empty space around the page, in units.
const MARGIN: f32 = 16.0;

/// The room [`LayoutOptions::header_height`] leaves for the title and subtitle of a file.
pub const HEADER_HEIGHT: f32 = 56.0;

/// The narrowest a step is drawn, in units, when the page allows it. The width
/// of a beat is chosen so that the shortest step of the pattern is at least this wide.
const MIN_STEP_WIDTH: f32 = 10.0;

/// The width a page gets when [`LayoutOptions::width`] is not a number.
pub const DEFAULT_PAGE_WIDTH: f32 = 1000.0;

/// The widest a page is made, in units, however much is asked for. A page
/// grows beyond it only when not even one beat fits (see [`layout`]), and
/// never beyond about three times this.
pub const MAX_PAGE_WIDTH: f32 = 20_000.0;

/// The most room [`LayoutOptions::label_width`] and [`LayoutOptions::header_height`] may take.
const MAX_MARGIN_ROOM: f32 = 1000.0;

/// The narrowest a beat may be drawn, in units, however long the shortest step.
const MIN_BEAT_WIDTH: f32 = 32.0;
/// How many times wider than its minimum a beat is stretched, at most, to fill the page.
const MAX_STRETCH: f32 = 4.0;
/// How far the band of a meeting reaches beyond the boxes, and the ring from its box.
const BAND_PAD: f32 = 3.0;
const RING_PAD: f32 = 1.0;
/// How far a restart tick reaches into its lane, and above it.
const TICK_INSIDE: f32 = 4.0;
/// The height of the beat ruler at the top of every line.
const RULER_HEIGHT: f32 = 16.0;
/// The height of one lane.
const LANE_HEIGHT: f32 = 20.0;
/// The space between two lanes.
const LANE_GAP: f32 = 4.0;
/// The space between two lines.
const LINE_GAP: f32 = 16.0;
/// The space kept free at the right edge of a step, so neighbours do not touch.
const STEP_GAP: f32 = 1.5;
/// The width of the room for one beat number.
const BEAT_NUMBER_WIDTH: f32 = 24.0;
/// How far a beat number sits to the right of its beat line.
const BEAT_NUMBER_INDENT: f32 = 3.0;

/// A rectangle on the page. A line is a rectangle with no width or no height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// The left edge.
    pub x: f32,
    /// The top edge.
    pub y: f32,
    /// The width.
    pub width: f32,
    /// The height.
    pub height: f32,
}

impl Rect {
    /// The right edge.
    #[must_use]
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    /// The bottom edge.
    #[must_use]
    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    /// The rectangle made `pad` larger on every side.
    fn grown(self, pad: f32) -> Self {
        Self {
            x: self.x - pad,
            y: self.y - pad,
            width: self.width + 2.0 * pad,
            height: self.height + 2.0 * pad,
        }
    }
}

/// How the shapes of a sheet are drawn, as far as the SVG file and the window
/// must agree. Where a shape goes is in the [`Sheet`]; these are the widths,
/// corner radii and strengths that both painters apply to it, defined once so
/// the file and the window cannot drift apart. Colours are each painter's own.
pub mod look {
    use syzygy_engine::Step;

    /// The corner radius of the box of a step.
    pub const STEP_RADIUS: f32 = 3.0;
    /// The corner radius of the ring round a box that meets another.
    pub const RING_RADIUS: f32 = 4.0;
    /// The corner radius of the band behind a meeting.
    pub const BAND_RADIUS: f32 = 5.0;
    /// The width of the beat lines and of the rules between lines.
    pub const GRID_WIDTH: f32 = 1.0;
    /// The width of the tick where a cell starts over.
    pub const RESTART_WIDTH: f32 = 1.5;
    /// The width of the ring round a box that meets another.
    pub const RING_WIDTH: f32 = 1.5;
    /// The width of the line that marks the end of the cycle.
    pub const CYCLE_END_WIDTH: f32 = 2.0;
    /// How much of the meeting colour the band behind a meeting keeps; the rest is see-through.
    pub const BAND_STRENGTH: f32 = 0.3;
    /// The size of the text of a lane label.
    pub const LANE_LABEL_SIZE: f32 = 11.0;
    /// The size of the text of a beat number.
    pub const BEAT_NUMBER_SIZE: f32 = 10.0;

    /// How tall a continued piece of a step is, as a share of a lane: a thin
    /// bar along the middle, so it is not mistaken for a stroke of its own.
    pub const TAIL_HEIGHT_SHARE: f32 = 1.0 / 3.0;
    /// How much of its strength a continued piece keeps.
    pub const TAIL_STRENGTH: f32 = 0.6;
    /// How much of its strength a lane that is not heard (muted, or not
    /// soloed) keeps: its boxes, its label and the rings round its boxes.
    /// Positions and the bands of meetings do not change.
    pub const INAUDIBLE_STRENGTH: f32 = 0.5;

    /// How much of its strength a lane keeps: all of it when it is heard,
    /// [`INAUDIBLE_STRENGTH`] when it is not.
    #[must_use]
    pub const fn lane_strength(audible: bool) -> f32 {
        if audible { 1.0 } else { INAUDIBLE_STRENGTH }
    }

    /// How opaque the file draws a step, from the loudest to a rest. (The
    /// window shades steps like the tiles of the rows, with `theme::step_strength`.)
    #[must_use]
    pub const fn step_opacity(kind: Step) -> f32 {
        match kind {
            Step::Accent => 1.0,
            Step::Stroke => 0.7,
            Step::Ghost => 0.35,
            Step::Rest => 0.1,
        }
    }
}

/// Which part of a step a [`Role::Step`] shape is. A step that crosses the
/// end of a line is cut there, into one piece for each line it lies in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece {
    /// The whole step: it lies in one line.
    Whole,
    /// The first piece of a step that goes on in the next line. It reaches
    /// the right edge of its line with no gap, and has no rounded corners there.
    First,
    /// A piece between the first and the last: it continues a step from the
    /// line before and goes on in the next.
    Middle,
    /// The last piece of a step that began in a line before.
    Last,
}

impl Piece {
    /// The piece that does or does not continue a step from the line before
    /// (`continued`), and does or does not go on in the next line (`runs_on`).
    const fn new(continued: bool, runs_on: bool) -> Self {
        match (continued, runs_on) {
            (false, false) => Self::Whole,
            (false, true) => Self::First,
            (true, true) => Self::Middle,
            (true, false) => Self::Last,
        }
    }

    /// Whether this piece continues a step from the line before. Such a piece
    /// is not a stroke, so it is drawn as a tail: a thin bar (see
    /// [`look::TAIL_HEIGHT_SHARE`]), fainter and with no corners.
    #[must_use]
    pub const fn is_tail(self) -> bool {
        matches!(self, Self::Middle | Self::Last)
    }
}

/// What a [`Shape`] stands for. The role says what to draw, not in which colour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    /// One step (or, where a step crosses the end of a line, one piece of it)
    /// of a lane. The rectangle is as wide as the step lasts, less a small gap.
    ///
    /// A piece that is a tail (see [`Piece::is_tail`]) is not a stroke, and
    /// its rectangle is as short as a tail is drawn. Only the first piece of
    /// a step is an attack with a full box, a ring or a band.
    Step {
        /// The lane, counted from 0 in track order.
        lane: usize,
        /// The strength of the step; [`Step::Rest`] for a rest.
        kind: Step,
        /// Which part of the step this is.
        piece: Piece,
    },
    /// The track's cell starts over here: a short tick that stands a little
    /// above its own lane. The rectangle has no width.
    Restart {
        /// The lane, counted from 0 in track order.
        lane: usize,
    },
    /// A beat. A line through all lanes: the rectangle has no width.
    BeatLine,
    /// The number of a beat, counted from 1, in the ruler.
    BeatNumber {
        /// The beat, counted from 1.
        beat: u64,
    },
    /// The name of a lane, at the left of its line.
    LaneLabel {
        /// The lane, counted from 0 in track order.
        lane: usize,
        /// The text.
        text: String,
    },
    /// Two or more lanes have a stroke at this time: a soft band behind the
    /// boxes, from the top of the first of those lanes to the bottom of the
    /// last, as wide as the narrowest box that meets there. The lanes in
    /// between that do not take part are spanned but have no ring.
    Meeting {
        /// The lanes that have a stroke, counted from 0.
        lanes: Vec<usize>,
    },
    /// A ring around the box of one lane that takes part in a meeting.
    MeetingRing {
        /// The lane, counted from 0 in track order.
        lane: usize,
    },
    /// Everything is back at its first step here. A line: no width.
    CycleEnd,
    /// The boundary between two lines. A line: the rectangle has no height.
    LineRule,
}

/// One thing to draw: a role and where it goes.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    /// What it stands for.
    pub role: Role,
    /// Where it goes on the page.
    pub rect: Rect,
}

/// One line of the sheet, like a system on a page of music: a whole number of beats.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// The beat this line starts on, counted from 0.
    pub first_beat: u64,
    /// The top edge of the line, in the page.
    pub top: f32,
    /// The bottom edge of the line, in the page.
    pub bottom: f32,
    /// Which of [`Sheet::shapes`] belong to this line.
    pub shapes: Range<usize>,
}

/// Where the playhead is: on which line and at which `x`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playhead {
    /// The line, counted from 0.
    pub line: usize,
    /// The distance from the left edge of the page.
    pub x: f32,
    /// The top of the line.
    pub top: f32,
    /// The bottom of the line.
    pub bottom: f32,
}

/// What [`layout`] needs to know besides the overview.
///
/// Any number may be given: [`layout`] makes it safe (see there), so a
/// non-number or an infinite value cannot make a page that is not finite.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutOptions {
    /// The width the page may have, in units. It grows only if not even one beat fits.
    pub width: f32,
    /// The room for the lane labels at the left of every line.
    pub label_width: f32,
    /// The room kept free above the first line, for a title.
    pub header_height: f32,
    /// The text of each lane's label, in lane order. A lane without one has an empty label.
    pub labels: Vec<String>,
}

/// The overview laid out on a page.
///
/// Every number in it is finite, and the shapes and lines agree with each
/// other (a line's range of shapes lies within the shapes). Unlike the open
/// data of [`Shape`] and [`Rect`], a sheet carries those invariants, so its
/// fields are private: only [`layout`] builds one, and the accessors read it.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    width: f32,
    height: f32,
    beat_width: f32,
    beats_per_line: u64,
    left: f32,
    cycle: f64,
    lines: Vec<Line>,
    shapes: Vec<Shape>,
}

impl Sheet {
    /// The width of the page.
    #[must_use]
    pub const fn width(&self) -> f32 {
        self.width
    }

    /// The height of the page.
    #[must_use]
    pub const fn height(&self) -> f32 {
        self.height
    }

    /// The width of one beat.
    #[must_use]
    pub const fn beat_width(&self) -> f32 {
        self.beat_width
    }

    /// How many beats a line holds (the last may hold fewer).
    #[must_use]
    pub const fn beats_per_line(&self) -> u64 {
        self.beats_per_line
    }

    /// The left edge of the beats on every line.
    #[must_use]
    pub const fn left(&self) -> f32 {
        self.left
    }

    /// The length of the cycle in beats, for placing a playhead.
    #[must_use]
    pub const fn cycle(&self) -> f64 {
        self.cycle
    }

    /// The lines, from the top.
    #[must_use]
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// Every shape. Within a line they are in the order to draw them: the
    /// ones drawn first are at the bottom.
    #[must_use]
    pub fn shapes(&self) -> &[Shape] {
        &self.shapes
    }

    /// The shapes of one line, or none if there is no such line.
    #[must_use]
    pub fn line_shapes(&self, line: usize) -> &[Shape] {
        self.lines
            .get(line)
            .and_then(|line| self.shapes.get(line.shapes.clone()))
            .unwrap_or_default()
    }

    /// Where the playhead is when playback is `beats` beats from the start.
    ///
    /// The position wraps around the cycle. `None` when `beats` is not a
    /// number or the sheet has no line. For drawing only, so it is a float.
    #[must_use]
    pub fn playhead(&self, beats: f64) -> Option<Playhead> {
        if !beats.is_finite() || self.cycle <= 0.0 {
            return None;
        }
        let within = beats.rem_euclid(self.cycle);
        let per_line = to_f64(self.beats_per_line);
        let index = floor_index(within / per_line).min(self.lines.len().checked_sub(1)?);
        let line = self.lines.get(index)?;
        let into_line = within - to_f64(line.first_beat);
        let x = self.left + narrow(into_line) * self.beat_width;
        Some(Playhead {
            line: index,
            x,
            top: line.top,
            bottom: line.bottom,
        })
    }
}

/// A colour in the SVG file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colour {
    /// Red.
    pub red: u8,
    /// Green.
    pub green: u8,
    /// Blue.
    pub blue: u8,
}

impl Colour {
    /// The colour with these components.
    #[must_use]
    pub const fn rgb(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.red, self.green, self.blue)
    }
}

/// The colours and the words of the SVG file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetStyle {
    /// One colour per lane. A lane past the end of the list starts over from the first.
    pub lanes: Vec<Colour>,
    /// The page.
    pub background: Colour,
    /// Text, beat lines and dividers.
    pub text: Colour,
    /// The marks where lanes meet.
    pub highlight: Colour,
    /// Whether each lane is heard, in lane order; a lane past the end of the
    /// list is heard. A lane that is not heard is drawn with only
    /// [`look::INAUDIBLE_STRENGTH`] of its strength, in the same places.
    pub audible: Vec<bool>,
    /// The title, which is also the name of the picture for screen readers.
    pub title: String,
    /// A line under the title.
    pub subtitle: String,
}

impl SheetStyle {
    /// Whether `lane` is heard: a lane past the end of [`Self::audible`] is.
    fn is_audible(&self, lane: usize) -> bool {
        self.audible.get(lane).copied().unwrap_or(true)
    }
}

/// Lays `overview` out on a page.
///
/// The width of a beat is at least what makes the shortest step
/// [`MIN_STEP_WIDTH`] wide (and at least 32 units). Lines hold whole beats
/// and break only on a beat. As few lines are made as the width needs, and
/// they are balanced: 28 beats that would fit 27 to a line are two lines of
/// 14, not 27 and 1. A beat is then stretched so that a full line fills the
/// width exactly (a cycle that fits on one line fills it too), by at most
/// four times, so a short cycle is not spread absurdly. The last line, if
/// shorter, keeps the same scale. A step that crosses the end of a line is
/// cut there: each piece lies in its own line and says which [`Piece`] it
/// is, the first runs on to the edge of its line, and the later ones are
/// drawn as thin tails, so that only the first looks like a stroke.
///
/// Every position is worked out from the exact time of the step, so two
/// strokes at the same time are at the same `x`, to the last bit.
///
/// The options are made safe first, so the sheet is always finite: a width
/// that is not a number becomes [`DEFAULT_PAGE_WIDTH`], and the width, the
/// label width and the header height are kept between 0 and
/// [`MAX_PAGE_WIDTH`] (the room for labels and header: 1,000). A beat is at
/// most [`MAX_PAGE_WIDTH`] wide, so a page that must grow to hold one beat
/// does not grow without bound, even if the steps are absurdly short.
#[must_use]
pub fn layout(overview: &Overview, options: &LayoutOptions) -> Sheet {
    let asked = options;
    let options = &Safe {
        label_width: safe(asked.label_width, 0.0, MAX_MARGIN_ROOM),
        header_height: safe(asked.header_height, 0.0, MAX_MARGIN_ROOM),
        labels: &asked.labels,
    };
    let page_width = safe(asked.width, DEFAULT_PAGE_WIDTH, MAX_PAGE_WIDTH);
    let shortest = overview
        .lanes()
        .iter()
        .flat_map(|lane| lane.steps.iter().map(|step| step.duration))
        .min()
        .unwrap_or(Beats::from_integer(1));
    let narrowest = (MIN_STEP_WIDTH / to_f32_ratio(shortest)).clamp(MIN_BEAT_WIDTH, MAX_PAGE_WIDTH);
    let left = MARGIN + options.label_width;
    let width = page_width.max(left + narrowest + MARGIN);
    let room = width - left - MARGIN;
    let most_per_line = to_u64(floor_index(f64::from(room / narrowest))).max(1);
    let total_beats = ceil_beats(overview.cycle());
    // The lines are balanced: as many as the widest line needs, each as short as that allows.
    let lines_needed = total_beats.div_ceil(most_per_line).max(1);
    let beats_per_line = total_beats.div_ceil(lines_needed).max(1);
    // A full line fills the room, within reason: a cycle of one beat is not stretched across the page.
    let beat_width = (room / to_f32(usize::try_from(beats_per_line.min(total_beats)).unwrap_or(1)))
        .min(narrowest * MAX_STRETCH);
    let line_count = usize::try_from(total_beats.div_ceil(beats_per_line)).unwrap_or(usize::MAX);
    let line_height = RULER_HEIGHT + to_f32(overview.lanes().len()) * (LANE_HEIGHT + LANE_GAP);
    let mut builder = Builder {
        overview,
        options,
        beat_width,
        left,
        beats_per_line,
        line_height,
        line_count,
        placed: Vec::new(),
    };
    builder.place(total_beats);

    // Within a line the lowest layer comes first, and shapes of one layer stay in the order found.
    // The shapes are taken out of the builder, which is still asked where each line is.
    let mut placed = std::mem::take(&mut builder.placed);
    placed.sort_by_key(|(line, layer, _)| (*line, *layer));
    let mut placed = placed.into_iter().peekable();
    let mut shapes = Vec::new();
    let mut lines = Vec::new();
    for number in 0..line_count {
        let first = shapes.len();
        while let Some((_, _, shape)) = placed.next_if(|(line, _, _)| *line == number) {
            shapes.push(shape);
        }
        let top = builder.line_top(number);
        lines.push(Line {
            first_beat: to_u64(number) * beats_per_line,
            top,
            bottom: top + line_height,
            shapes: first..shapes.len(),
        });
    }
    let end = lines
        .last()
        .map_or(MARGIN + options.header_height, |line| line.bottom);
    Sheet {
        width,
        height: end + MARGIN,
        beat_width,
        beats_per_line,
        left,
        cycle: ratio_to_f64(overview.cycle()),
        lines,
        shapes,
    }
}

/// The options as [`layout`] uses them: every number made safe.
struct Safe<'a> {
    label_width: f32,
    header_height: f32,
    labels: &'a [String],
}

/// `value` as a size between 0 and `most`; `fallback` if it is not a number.
fn safe(value: f32, fallback: f32, most: f32) -> f32 {
    if value.is_nan() {
        fallback
    } else {
        value.clamp(0.0, most)
    }
}

/// Which layer of a line a shape goes in: the line rule and beat lines, the
/// bands of meetings, the steps, the rings, ticks and end of the cycle, and the text.
/// From the lowest, which is drawn first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Layer {
    Grid,
    Band,
    Steps,
    Marks,
    Text,
}

/// What the lines of one sheet have in common, and the shapes found so far.
struct Builder<'a> {
    overview: &'a Overview,
    options: &'a Safe<'a>,
    beat_width: f32,
    left: f32,
    beats_per_line: u64,
    line_height: f32,
    line_count: usize,
    /// Every shape with its line and layer, in the order found.
    placed: Vec<(usize, Layer, Shape)>,
}

impl Builder<'_> {
    /// The line that the time `time` falls in.
    fn line_of(&self, time: Beats) -> usize {
        usize::try_from(time.floor().to_integer() / self.beats_per_line).unwrap_or(usize::MAX)
    }

    /// The beat that `line` starts on.
    fn line_start(&self, line: usize) -> Beats {
        Beats::from_integer(to_u64(line) * self.beats_per_line)
    }

    /// The `x` of `time` in `line`.
    fn x(&self, line: usize, time: Beats) -> f32 {
        let into = ratio_to_f64(time) - to_f64(to_u64(line) * self.beats_per_line);
        self.left + narrow(into) * self.beat_width
    }

    /// The top of line number `line`.
    fn line_top(&self, line: usize) -> f32 {
        MARGIN + self.options.header_height + to_f32(line) * (self.line_height + LINE_GAP)
    }

    /// The top of `lane` in `line`.
    fn lane_top(&self, number: usize, lane: usize) -> f32 {
        self.line_top(number) + RULER_HEIGHT + to_f32(lane) * (LANE_HEIGHT + LANE_GAP)
    }

    /// Adds a shape to a layer of `line`.
    fn add(&mut self, line: usize, layer: Layer, role: Role, rect: Rect) {
        self.placed.push((line, layer, Shape { role, rect }));
    }

    /// Finds every shape of the sheet. Each step, divider and meeting is
    /// looked at once, however many lines there are.
    fn place(&mut self, total_beats: u64) {
        let cycle = self.overview.cycle();
        for line in 0..self.line_count {
            let top = self.line_top(line);
            if line > 0 {
                let end = self.line_start(line + 1).min(cycle);
                let rect = Rect {
                    x: MARGIN,
                    y: top - LINE_GAP / 2.0,
                    width: self.x(line, end) - MARGIN,
                    height: 0.0,
                };
                self.add(line, Layer::Grid, Role::LineRule, rect);
            }
            for lane in 0..self.overview.lanes().len() {
                let text = self.options.labels.get(lane).cloned().unwrap_or_default();
                let rect = Rect {
                    x: MARGIN,
                    y: self.lane_top(line, lane),
                    width: self.options.label_width,
                    height: LANE_HEIGHT,
                };
                self.add(line, Layer::Text, Role::LaneLabel { lane, text }, rect);
            }
        }
        for beat in 0..total_beats {
            let line = self.line_of(Beats::from_integer(beat));
            let top = self.line_top(line);
            let x = self.x(line, Beats::from_integer(beat));
            let rect = Rect {
                x,
                y: top + RULER_HEIGHT,
                width: 0.0,
                height: self.line_height - RULER_HEIGHT,
            };
            self.add(line, Layer::Grid, Role::BeatLine, rect);
            let rect = Rect {
                x: x + BEAT_NUMBER_INDENT,
                y: top,
                width: BEAT_NUMBER_WIDTH,
                height: RULER_HEIGHT,
            };
            self.add(line, Layer::Text, Role::BeatNumber { beat: beat + 1 }, rect);
        }
        for (lane, steps) in self.overview.lanes().iter().enumerate() {
            for step in &steps.steps {
                self.place_step(lane, step);
            }
        }
        for meeting in self.overview.meetings() {
            let line = self.line_of(meeting.time);
            let boxes = self.boxes_meeting(meeting, line);
            // From the leftmost and topmost box to the lowest, as wide as the narrowest.
            let (mut left, mut top, mut bottom, mut narrow) =
                (f32::MAX, f32::MAX, 0.0_f32, f32::MAX);
            for (_, rect) in &boxes {
                left = left.min(rect.x);
                top = top.min(rect.y);
                bottom = bottom.max(rect.bottom());
                narrow = narrow.min(rect.width);
            }
            let band = Rect {
                x: left,
                y: top,
                width: narrow,
                height: bottom - top,
            }
            .grown(BAND_PAD);
            let role = Role::Meeting {
                lanes: meeting.lanes.clone(),
            };
            self.add(line, Layer::Band, role, band);
            for (lane, rect) in boxes {
                let ring = rect.grown(RING_PAD);
                self.add(line, Layer::Marks, Role::MeetingRing { lane }, ring);
            }
        }
        // The cycle ends on the last line, where everything is at its first step again.
        let last = self.line_count.saturating_sub(1);
        let rect = Rect {
            x: self.x(last, cycle),
            y: self.line_top(last) + RULER_HEIGHT,
            width: 0.0,
            height: self.line_height - RULER_HEIGHT,
        };
        self.add(last, Layer::Marks, Role::CycleEnd, rect);
    }

    /// Adds the pieces of one step, one for each line it lies in, and its
    /// divider if it is where a cell starts over.
    fn place_step(&mut self, lane: usize, step: &LaneStep) {
        let finish = step.start + step.duration;
        let first = self.line_of(step.start);
        if step.restart && step.start > Beats::from_integer(0) {
            let rect = Rect {
                x: self.x(first, step.start),
                y: self.lane_top(first, lane) - LANE_GAP,
                width: 0.0,
                height: LANE_GAP + TICK_INSIDE,
            };
            self.add(first, Layer::Marks, Role::Restart { lane }, rect);
        }
        let mut current = first;
        loop {
            let mut rect = self.piece_rect(lane, current, step.start, finish);
            let runs_on = finish > self.line_start(current + 1);
            let piece = Piece::new(current > first, runs_on);
            if piece.is_tail() {
                let height = LANE_HEIGHT * look::TAIL_HEIGHT_SHARE;
                rect.y += (LANE_HEIGHT - height) / 2.0;
                rect.height = height;
            }
            let role = Role::Step {
                lane,
                kind: step.kind,
                piece,
            };
            self.add(current, Layer::Steps, role, rect);
            if !runs_on {
                break;
            }
            current += 1;
        }
    }

    /// The box of the part of a step, from `start` to `finish`, that lies in
    /// line `number`. Where the step goes on in the next line it has no gap at its right.
    fn piece_rect(&self, lane: usize, number: usize, start: Beats, finish: Beats) -> Rect {
        let begin = start.max(self.line_start(number));
        let end = finish.min(self.line_start(number + 1));
        let full = narrow(ratio_to_f64(end) - ratio_to_f64(begin)) * self.beat_width;
        let gap = if finish > end {
            0.0
        } else {
            STEP_GAP.min(full / 4.0)
        };
        Rect {
            x: self.x(number, begin),
            y: self.lane_top(number, lane),
            width: full - gap,
            height: LANE_HEIGHT,
        }
    }

    /// The boxes in line `number` of the strokes that make up `meeting`, with their lanes.
    fn boxes_meeting(&self, meeting: &Meeting, number: usize) -> Vec<(usize, Rect)> {
        meeting
            .lanes
            .iter()
            .filter_map(|&lane| {
                let steps = &self.overview.lanes().get(lane)?.steps;
                let step = steps.get(steps.partition_point(|step| step.start < meeting.time))?;
                Some((
                    lane,
                    self.piece_rect(lane, number, step.start, step.start + step.duration),
                ))
            })
            .collect()
    }
}

/// Writes the sheet as an SVG 1.1 file.
///
/// The file stands alone: no fonts, scripts or other files are used. Every
/// text that came from outside is escaped, so a title taken from a file name
/// cannot add anything to the picture. The same sheet and style always give
/// the same bytes.
///
/// # Errors
///
/// [`ExportError::Svg`] if `writer` cannot be written.
pub fn write_overview_svg<W: Write>(
    writer: &mut W,
    sheet: &Sheet,
    style: &SheetStyle,
) -> Result<(), ExportError> {
    write_svg(writer, sheet, style).map_err(ExportError::Svg)
}

fn write_svg<W: Write>(w: &mut W, sheet: &Sheet, style: &SheetStyle) -> std::io::Result<()> {
    let (width, height) = (number(sheet.width), number(sheet.height));
    let text = style.text.hex();
    writeln!(w, r#"<?xml version="1.0" encoding="UTF-8"?>"#)?;
    writeln!(
        w,
        r#"<svg xmlns="http://www.w3.org/2000/svg" version="1.1" width="{width}" height="{height}" viewBox="0 0 {width} {height}" font-family="sans-serif">"#
    )?;
    writeln!(w, "<title>{}</title>", escape(&style.title))?;
    writeln!(w, "<desc>{}</desc>", escape(&style.subtitle))?;
    writeln!(
        w,
        r#"<rect x="0" y="0" width="{width}" height="{height}" fill="{}"/>"#,
        style.background.hex()
    )?;
    writeln!(
        w,
        r#"<text x="{}" y="{}" font-size="18" font-weight="bold" fill="{text}">{}</text>"#,
        number(MARGIN),
        number(MARGIN + 18.0),
        escape(&style.title)
    )?;
    writeln!(
        w,
        r#"<text x="{}" y="{}" font-size="12" fill="{text}" fill-opacity="0.7">{}</text>"#,
        number(MARGIN),
        number(MARGIN + 38.0),
        escape(&style.subtitle)
    )?;
    for shape in &sheet.shapes {
        write_shape(w, shape, style, &text)?;
    }
    writeln!(w, "</svg>")
}

fn write_shape<W: Write>(
    w: &mut W,
    shape: &Shape,
    style: &SheetStyle,
    text: &str,
) -> std::io::Result<()> {
    let rect = shape.rect;
    let (x, y) = (number(rect.x), number(rect.y));
    let vertical = |w: &mut W, colour: &str, stroke: f32, opacity: f32| {
        writeln!(
            w,
            r#"<line x1="{x}" y1="{y}" x2="{x}" y2="{}" stroke="{colour}" stroke-width="{}" stroke-opacity="{}"/>"#,
            number(rect.bottom()),
            number(stroke),
            number(opacity)
        )
    };
    match &shape.role {
        Role::Step { lane, kind, piece } => write_step(w, shape, style, *lane, *kind, *piece),
        Role::Restart { .. } => vertical(w, text, look::RESTART_WIDTH, 0.55),
        Role::BeatLine => vertical(w, text, look::GRID_WIDTH, 0.18),
        Role::CycleEnd => vertical(w, text, look::CYCLE_END_WIDTH, 0.9),
        Role::Meeting { .. } => writeln!(
            w,
            r#"<rect x="{x}" y="{y}" width="{}" height="{}" rx="{}" fill="{}" fill-opacity="{}"/>"#,
            number(rect.width),
            number(rect.height),
            number(look::BAND_RADIUS),
            style.highlight.hex(),
            number(look::BAND_STRENGTH)
        ),
        Role::MeetingRing { lane } => writeln!(
            w,
            r#"<rect x="{x}" y="{y}" width="{}" height="{}" rx="{}" fill="none" stroke="{}" stroke-width="{}"{}/>"#,
            number(rect.width),
            number(rect.height),
            number(look::RING_RADIUS),
            style.highlight.hex(),
            number(look::RING_WIDTH),
            dimmed_attribute(style, *lane, "stroke-opacity"),
        ),
        Role::LineRule => writeln!(
            w,
            r#"<line x1="{x}" y1="{y}" x2="{}" y2="{y}" stroke="{text}" stroke-width="{}" stroke-opacity="0.25"/>"#,
            number(rect.right()),
            number(look::GRID_WIDTH)
        ),
        Role::LaneLabel { lane, text: label } => writeln!(
            w,
            r#"<text x="{x}" y="{}" font-size="{}" fill="{text}"{}>{}</text>"#,
            number(rect.y + rect.height / 2.0 + 4.0),
            number(look::LANE_LABEL_SIZE),
            dimmed_attribute(style, *lane, "fill-opacity"),
            escape(label)
        ),
        Role::BeatNumber { beat } => writeln!(
            w,
            r#"<text x="{x}" y="{}" font-size="{}" fill="{text}" fill-opacity="0.7">{beat}</text>"#,
            number(rect.bottom() - 4.0),
            number(look::BEAT_NUMBER_SIZE)
        ),
    }
}

/// Writes one piece of a step: a rounded box, a box that runs on to the next
/// line (square at the right), or a tail (a plain thin bar).
fn write_step<W: Write>(
    w: &mut W,
    shape: &Shape,
    style: &SheetStyle,
    lane: usize,
    kind: Step,
    piece: Piece,
) -> std::io::Result<()> {
    let rect = shape.rect;
    let (x, y) = (number(rect.x), number(rect.y));
    let colour = style
        .lanes
        .get(lane % style.lanes.len().max(1))
        .unwrap_or(&style.text);
    // A tail is a plain bar: fainter, and with no corners, so it cannot pass for a stroke.
    let (tail, radius) = if piece.is_tail() {
        (look::TAIL_STRENGTH, 0.0)
    } else {
        (1.0, look::STEP_RADIUS)
    };
    let heard = look::lane_strength(style.is_audible(lane));
    let opacity = number(look::step_opacity(kind) * tail * heard);
    if piece == Piece::First {
        // Rounded at the left, square where it runs on to the next line.
        let round = look::STEP_RADIUS.min(rect.width / 2.0);
        let right = number(rect.right());
        let bottom = number(rect.bottom());
        writeln!(
            w,
            r#"<path d="M{} {y} H{right} V{bottom} H{} A{r} {r} 0 0 1 {x} {} V{} A{r} {r} 0 0 1 {} {y} Z" fill="{}" fill-opacity="{opacity}"/>"#,
            number(rect.x + round),
            number(rect.x + round),
            number(rect.bottom() - round),
            number(rect.y + round),
            number(rect.x + round),
            colour.hex(),
            r = number(round),
        )
    } else {
        writeln!(
            w,
            r#"<rect x="{x}" y="{y}" width="{}" height="{}" rx="{}" fill="{}" fill-opacity="{opacity}"/>"#,
            number(rect.width),
            number(rect.height),
            number(radius),
            colour.hex(),
        )
    }
}

/// ` name="strength"` for a lane that is not heard, and nothing for one that is.
fn dimmed_attribute(style: &SheetStyle, lane: usize, name: &str) -> String {
    if style.is_audible(lane) {
        String::new()
    } else {
        format!(r#" {name}="{}""#, number(look::INAUDIBLE_STRENGTH))
    }
}

/// A number as short text: at most two decimals, none when whole. A value
/// that is not finite is written as 0, so the file never holds `NaN` or `inf`.
fn number(value: f32) -> String {
    if !value.is_finite() {
        return "0".to_owned();
    }
    let text = format!("{value:.2}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    // "-0" is what a tiny negative value rounds to.
    if trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// `text` with everything that XML does not allow in text, or that could
/// start markup, made harmless.
///
/// The five special characters become entities. Characters XML 1.0 forbids
/// altogether (most control characters) are dropped.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\t' | '\n' | '\r' => escaped.push(character),
            other if other < ' ' || matches!(other, '\u{FFFE}' | '\u{FFFF}') => {}
            other => escaped.push(other),
        }
    }
    escaped
}

/// A time in beats rounded up to a whole number of beats.
///
/// Done by hand because `Ratio::ceil` overflows when numerator and denominator are both large.
fn ceil_beats(value: Beats) -> u64 {
    value.numer().div_ceil(*value.denom())
}

/// A time in beats as `f64`, for drawing only. Beyond the 2^53 that an `f64`
/// holds exactly it is rounded, which no drawing can show.
#[expect(clippy::cast_precision_loss)]
fn ratio_to_f64(value: Beats) -> f64 {
    *value.numer() as f64 / *value.denom() as f64
}

/// A time in beats as `f32`, for drawing only.
fn to_f32_ratio(value: Beats) -> f32 {
    narrow(ratio_to_f64(value))
}

/// An `f64` as `f32`. The precision lost is far below a unit of the page.
#[expect(clippy::cast_possible_truncation)]
const fn narrow(value: f64) -> f32 {
    value as f32
}

/// A whole number as `f64`.
// Beat numbers are small.
#[expect(clippy::cast_precision_loss)]
const fn to_f64(value: u64) -> f64 {
    value as f64
}

/// A small count as `f32`.
// Lane and line counts are small.
#[expect(clippy::cast_precision_loss)]
const fn to_f32(value: usize) -> f32 {
    value as f32
}

/// An index as a `u64`, which it always fits in.
const fn to_u64(value: usize) -> u64 {
    value as u64
}

/// The whole part of a number, as an index; 0 for a negative number or NaN.
// The value is floored and made non-negative first; a cast to `usize` saturates.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn floor_index(value: f64) -> usize {
    value.max(0.0).floor() as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::error::Error;
    use syzygy_engine::{Cell, Instrument, Pattern, StepDuration, Track};

    type TestResult = Result<(), Box<dyn Error>>;

    const EPSILON: f32 = 1e-3;

    fn pattern(tracks: &[(&str, StepDuration)]) -> Result<Pattern, Box<dyn Error>> {
        let mut built = Vec::new();
        for (text, step) in tracks {
            built.push(Track {
                instrument: Instrument::Kick,
                cell: text.parse()?,
                step: *step,
            });
        }
        Ok(Pattern { tracks: built })
    }

    fn options(width: f32, lanes: usize) -> LayoutOptions {
        LayoutOptions {
            width,
            label_width: 40.0,
            header_height: 0.0,
            labels: (0..lanes)
                .map(|lane| format!("Lane {}", lane + 1))
                .collect(),
        }
    }

    fn sheet_of(tracks: &[(&str, StepDuration)], width: f32) -> Result<Sheet, Box<dyn Error>> {
        let overview = Overview::new(&pattern(tracks)?)?;
        Ok(layout(&overview, &options(width, tracks.len())))
    }

    fn showcase() -> [(&'static str, StepDuration); 3] {
        [
            ("X...", StepDuration::SIXTEENTH),
            ("X..", StepDuration::SIXTEENTH),
            ("X.xx.", StepDuration::SIXTEENTH),
        ]
    }

    fn style() -> SheetStyle {
        SheetStyle {
            lanes: vec![Colour::rgb(255, 0, 0)],
            background: Colour::rgb(255, 255, 255),
            text: Colour::rgb(0, 0, 0),
            highlight: Colour::rgb(255, 255, 0),
            audible: Vec::new(),
            title: "T".to_owned(),
            subtitle: "S".to_owned(),
        }
    }

    fn svg(sheet: &Sheet, style: &SheetStyle) -> Result<String, Box<dyn Error>> {
        let mut bytes = Vec::new();
        write_overview_svg(&mut bytes, sheet, style)?;
        Ok(String::from_utf8(bytes)?)
    }

    /// The steps of one lane in one line, as (x, width), left to right.
    fn steps_of(sheet: &Sheet, number: usize, lane: usize) -> Vec<(f32, f32)> {
        sheet
            .line_shapes(number)
            .iter()
            .filter_map(|shape| match shape.role {
                Role::Step { lane: of, .. } if of == lane => Some((shape.rect.x, shape.rect.width)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_tiny_pattern_is_written_exactly() -> TestResult {
        let sheet = sheet_of(&[("X.", StepDuration::QUARTER)], 200.0)?;
        let expected = r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" version="1.1" width="200" height="72" viewBox="0 0 200 72" font-family="sans-serif">
<title>T</title>
<desc>S</desc>
<rect x="0" y="0" width="200" height="72" fill="#ffffff"/>
<text x="16" y="34" font-size="18" font-weight="bold" fill="#000000">T</text>
<text x="16" y="54" font-size="12" fill="#000000" fill-opacity="0.7">S</text>
<line x1="56" y1="32" x2="56" y2="56" stroke="#000000" stroke-width="1" stroke-opacity="0.18"/>
<line x1="120" y1="32" x2="120" y2="56" stroke="#000000" stroke-width="1" stroke-opacity="0.18"/>
<rect x="56" y="32" width="62.5" height="20" rx="3" fill="#ff0000" fill-opacity="1"/>
<rect x="120" y="32" width="62.5" height="20" rx="3" fill="#ff0000" fill-opacity="0.1"/>
<line x1="184" y1="32" x2="184" y2="56" stroke="#000000" stroke-width="2" stroke-opacity="0.9"/>
<text x="16" y="46" font-size="11" fill="#000000">Lane 1</text>
<text x="59" y="28" font-size="10" fill="#000000" fill-opacity="0.7">1</text>
<text x="123" y="28" font-size="10" fill="#000000" fill-opacity="0.7">2</text>
</svg>
"##;
        assert_eq!(svg(&sheet, &style())?, expected);
        Ok(())
    }

    #[test]
    fn a_meeting_is_a_soft_band_and_rings_and_a_restart_is_a_light_tick_in_the_file() -> TestResult
    {
        let tracks = [("X", StepDuration::QUARTER), ("Xx", StepDuration::QUARTER)];
        let text = svg(&sheet_of(&tracks, 400.0)?, &style())?;
        // The two lanes meet twice (at 0 and at 1): a band behind each pair and a ring round each box.
        assert_eq!(
            text.matches(r##"rx="5" fill="#ffff00" fill-opacity="0.3"/>"##)
                .count(),
            2
        );
        assert_eq!(
            text.matches(r##"rx="4" fill="none" stroke="#ffff00" stroke-width="1.5"/>"##)
                .count(),
            4
        );
        // The tick is thin and light, and nothing is drawn as a bar of the highlight colour.
        assert_eq!(
            text.matches(r#"stroke-width="1.5" stroke-opacity="0.55"/>"#)
                .count(),
            1
        );
        assert!(!text.contains(r##"stroke="#ffff00" stroke-width="3""##));
        Ok(())
    }

    #[test]
    fn the_same_sheet_gives_the_same_bytes() -> TestResult {
        let sheet = sheet_of(&showcase(), 1000.0)?;
        assert_eq!(svg(&sheet, &style())?, svg(&sheet, &style())?);
        Ok(())
    }

    #[test]
    fn the_shortest_step_is_at_least_the_minimum_width_and_a_triplet_is_wider() -> TestResult {
        let tracks = [
            ("X", StepDuration::new(1, 32)?),
            ("X", StepDuration::EIGHTH_TRIPLET),
        ];
        let sheet = sheet_of(&tracks, 1000.0)?;
        let thirty_second = steps_of(&sheet, 0, 0);
        let triplet = steps_of(&sheet, 0, 1);
        let (_, narrow) = thirty_second.first().copied().ok_or("no step")?;
        let (_, wide) = triplet.first().copied().ok_or("no step")?;
        // The gap between steps is not part of the minimum.
        assert!(narrow + STEP_GAP >= MIN_STEP_WIDTH - EPSILON);
        assert!(wide > narrow);
        // A thirty-second is 1/32 of a beat, which is 10 units, so a beat is at
        // least 320. The one beat of the cycle then fills the page (1000 less 56 and 16).
        assert!((sheet.beat_width - 928.0).abs() < EPSILON);
        Ok(())
    }

    #[test]
    fn a_beat_is_never_narrower_than_the_minimum() -> TestResult {
        // A page too narrow for one beat grows to hold it, and no more.
        let sheet = sheet_of(&[("X", StepDuration::QUARTER)], 10.0)?;
        assert!((sheet.beat_width - MIN_BEAT_WIDTH).abs() < EPSILON);
        Ok(())
    }

    #[test]
    fn a_cycle_that_fits_on_one_line_fills_the_width() -> TestResult {
        // 3 beats on a page with 328 units of room: 328 / 3 per beat.
        let sheet = sheet_of(&[("Xx.", StepDuration::QUARTER)], 400.0)?;
        assert_eq!(sheet.lines.len(), 1);
        assert!((sheet.beat_width - 328.0 / 3.0).abs() < EPSILON);
        let end = sheet.left + 3.0 * sheet.beat_width;
        assert!((end - (sheet.width - MARGIN)).abs() < EPSILON);
        Ok(())
    }

    #[test]
    fn a_beat_is_stretched_at_most_four_times() -> TestResult {
        let sheet = sheet_of(&[("X", StepDuration::QUARTER)], 1000.0)?;
        assert!((sheet.beat_width - 4.0 * MIN_BEAT_WIDTH).abs() < EPSILON);
        assert!((sheet.width - 1000.0).abs() < EPSILON);
        Ok(())
    }

    #[test]
    fn full_lines_fill_the_width_and_the_last_line_keeps_the_scale() -> TestResult {
        // The shortest step is a quarter of a beat, so a beat is 40 at least.
        // A page with room for 4.5 of them holds 4 beats and stretches them to 45.
        let sheet = sheet_of(&showcase(), 56.0 + 4.5 * 40.0 + MARGIN)?;
        assert_eq!(sheet.beats_per_line, 4);
        assert!((sheet.beat_width - 45.0).abs() < EPSILON);
        assert!((sheet.left + 4.0 * sheet.beat_width - (sheet.width - MARGIN)).abs() < EPSILON);
        // 15 beats: three full lines and one of 3 beats, at the same scale.
        assert_eq!(sheet.lines.len(), 4);
        let beat_xs: Vec<f32> = sheet
            .line_shapes(3)
            .iter()
            .filter(|shape| shape.role == Role::BeatLine)
            .map(|shape| shape.rect.x)
            .collect();
        assert_eq!(beat_xs.len(), 3);
        for (first, second) in beat_xs.iter().zip(beat_xs.iter().skip(1)) {
            assert!((second - first - sheet.beat_width).abs() < EPSILON);
        }
        Ok(())
    }

    #[test]
    fn lines_hold_whole_beats_and_start_on_a_beat() -> TestResult {
        // 15 beats in a page that holds 4 beats of 40 units.
        let sheet = sheet_of(&showcase(), 56.0 + 4.0 * 40.0 + MARGIN)?;
        assert_eq!(sheet.beats_per_line, 4);
        let firsts: Vec<u64> = sheet.lines.iter().map(|line| line.first_beat).collect();
        assert_eq!(firsts, vec![0, 4, 8, 12]);
        for (number, line) in sheet.lines.iter().enumerate() {
            // The first step of every lane starts exactly at the left edge.
            for lane in 0..3 {
                let first = steps_of(&sheet, number, lane)
                    .first()
                    .copied()
                    .ok_or("no step")?;
                assert!((first.0 - sheet.left).abs() < EPSILON);
            }
            // The numbers of the beats of a line are the ones it covers.
            let beats: Vec<u64> = sheet
                .line_shapes(number)
                .iter()
                .filter_map(|shape| match shape.role {
                    Role::BeatNumber { beat } => Some(beat),
                    _ => None,
                })
                .collect();
            let last = (line.first_beat + 4).min(15);
            assert_eq!(beats, (line.first_beat + 1..=last).collect::<Vec<_>>());
        }
        // The last line is cut at the end of the cycle: 3 beats, and the cycle end is there.
        let ends: Vec<f32> = sheet
            .line_shapes(3)
            .iter()
            .filter(|shape| shape.role == Role::CycleEnd)
            .map(|shape| shape.rect.x)
            .collect();
        assert_eq!(ends.len(), 1);
        assert!(
            (ends.first().copied().ok_or("no end")? - (sheet.left + 3.0 * 40.0)).abs() < EPSILON
        );
        // Only lines after the first have a rule above them.
        let rules: Vec<usize> = (0..4)
            .filter(|line| {
                sheet
                    .line_shapes(*line)
                    .iter()
                    .any(|shape| shape.role == Role::LineRule)
            })
            .collect();
        assert_eq!(rules, vec![1, 2, 3]);
        Ok(())
    }

    #[test]
    fn a_step_that_crosses_the_end_of_a_line_is_cut_in_two() -> TestResult {
        // Steps of 4/5 beat: the second one runs from 4/5 to 8/5, across beat 1.
        let tracks = [("Xx", StepDuration::tuplet(5, 4)?)];
        // The shortest step is 4/5 beat, so a beat is the minimum, 32 units wide;
        // the page holds exactly one beat per line.
        let sheet = sheet_of(&tracks, 56.0 + 32.0 + MARGIN)?;
        assert_eq!(sheet.beats_per_line, 1);
        let pieces: Vec<(usize, Piece, f32)> = (0..sheet.lines.len())
            .flat_map(|line| {
                sheet
                    .line_shapes(line)
                    .iter()
                    .filter_map(move |shape| match shape.role {
                        Role::Step {
                            piece,
                            kind: Step::Stroke,
                            ..
                        } => Some((line, piece, shape.rect.width)),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        // The stroke step (4/5 to 8/5) is a piece of 1/5 beat in line 0 and 3/5 in line 1.
        assert_eq!(pieces.len(), 2);
        let (first, second) = (
            pieces.first().ok_or("no piece")?,
            pieces.get(1).ok_or("no piece")?,
        );
        assert_eq!((first.0, first.1), (0, Piece::First));
        assert_eq!((second.0, second.1), (1, Piece::Last));
        assert!(first.2 > 0.0 && second.2 > 0.0);
        assert!(first.2 < second.2);
        Ok(())
    }

    #[test]
    fn a_step_is_whole_or_cut_into_a_first_piece_a_last_piece_and_those_between() -> TestResult {
        // One beat to a line: a step of 5/2 beats lies in three lines, a step of half a beat in one.
        let tracks = [
            ("X", StepDuration::new(5, 2)?),
            ("x.", StepDuration::EIGHTH),
        ];
        let sheet = sheet_of(&tracks, 56.0 + 32.0 + MARGIN)?;
        assert_eq!(sheet.beats_per_line, 1);
        let pieces = |lane: usize| -> Vec<Piece> {
            sheet
                .shapes()
                .iter()
                .filter_map(|shape| match shape.role {
                    Role::Step {
                        lane: of, piece, ..
                    } if of == lane => Some(piece),
                    _ => None,
                })
                .collect()
        };
        // The cycle is 5 beats: two long steps, each in three lines, and ten short ones.
        let cut = [Piece::First, Piece::Middle, Piece::Last];
        assert_eq!(pieces(0), [cut, cut].concat());
        assert_eq!(pieces(1), vec![Piece::Whole; 10]);
        // Only a piece that continues a step from the line before is a tail.
        let all = [Piece::Whole, Piece::First, Piece::Middle, Piece::Last];
        assert_eq!(all.map(Piece::is_tail), [false, false, true, true]);
        Ok(())
    }

    #[test]
    fn nothing_leaves_the_page_and_no_steps_overlap() -> TestResult {
        let tracks = [
            ("X.xx.", StepDuration::SIXTEENTH),
            ("Xxx", StepDuration::EIGHTH_TRIPLET),
            ("Xx", StepDuration::tuplet(5, 4)?),
        ];
        for width in [60.0, 300.0, 640.0, 1000.0, 2000.0] {
            let sheet = sheet_of(&tracks, width)?;
            assert_inside_and_apart(&sheet);
        }
        Ok(())
    }

    fn assert_inside_and_apart(sheet: &Sheet) {
        for shape in &sheet.shapes {
            let rect = shape.rect;
            assert!(rect.x >= 0.0 && rect.y >= 0.0, "{shape:?}");
            assert!(
                rect.right() <= sheet.width + EPSILON,
                "{shape:?} in {}",
                sheet.width
            );
            assert!(rect.bottom() <= sheet.height + EPSILON, "{shape:?}");
        }
        for line in 0..sheet.lines.len() {
            for lane in 0..3 {
                let steps = steps_of(sheet, line, lane);
                for (before, after) in steps.iter().zip(steps.iter().skip(1)) {
                    assert!(before.0 + before.1 <= after.0 + EPSILON);
                }
            }
        }
    }

    #[test]
    fn the_boxes_of_a_meeting_are_at_exactly_the_same_x() -> TestResult {
        let sheet = sheet_of(&showcase(), 56.0 + 4.0 * 40.0 + MARGIN)?;
        let mut checked = 0;
        for line in 0..sheet.lines.len() {
            let shapes = sheet.line_shapes(line);
            for shape in shapes {
                let Role::Meeting { lanes } = &shape.role else {
                    continue;
                };
                assert!(lanes.len() >= 2);
                let rings: Vec<&Shape> = shapes
                    .iter()
                    .filter(|other| {
                        matches!(other.role, Role::MeetingRing { lane } if lanes.contains(&lane))
                            && (other.rect.x + RING_PAD - (shape.rect.x + BAND_PAD)).abs() < EPSILON
                    })
                    .collect();
                assert_eq!(rings.len(), lanes.len());
                // The rings of one meeting start at the very same x, to the last bit.
                let first = rings.first().ok_or("a meeting without rings")?;
                assert!(
                    rings
                        .iter()
                        .all(|ring| ring.rect.x.to_bits() == first.rect.x.to_bits())
                );
                checked += 1;
            }
        }
        // Every meeting of the overview was drawn, and was checked.
        let overview = Overview::new(&pattern(&showcase())?)?;
        assert_eq!(checked, overview.meetings().len());
        assert!(checked > 1);
        Ok(())
    }

    /// The step boxes of `lane` in the sheet, in the order of the shapes.
    fn boxes_of(sheet: &Sheet, lane: usize) -> Vec<Rect> {
        sheet
            .shapes
            .iter()
            .filter_map(|shape| match shape.role {
                Role::Step { lane: of, .. } if of == lane => Some(shape.rect),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_meeting_rings_exactly_the_boxes_that_take_part() -> TestResult {
        // The kick and the hi-hat meet at the start while the snare between them rests.
        let tracks = [
            ("X.", StepDuration::QUARTER),
            (".X", StepDuration::QUARTER),
            ("X.", StepDuration::QUARTER),
        ];
        let sheet = sheet_of(&tracks, 1000.0)?;
        let bands: Vec<&Shape> = sheet
            .shapes
            .iter()
            .filter(|shape| matches!(shape.role, Role::Meeting { .. }))
            .collect();
        assert_eq!(bands.len(), 1);
        let band = bands.first().ok_or("no meeting")?;
        assert_eq!(band.role, Role::Meeting { lanes: vec![0, 2] });
        let rings: Vec<(usize, Rect)> = sheet
            .shapes
            .iter()
            .filter_map(|shape| match shape.role {
                Role::MeetingRing { lane } => Some((lane, shape.rect)),
                _ => None,
            })
            .collect();
        // Lanes 0 and 2 have a ring, lane 1 does not, and each ring hugs its box.
        assert_eq!(
            rings.iter().map(|(lane, _)| *lane).collect::<Vec<_>>(),
            [0, 2]
        );
        for (lane, ring) in &rings {
            let first = *boxes_of(&sheet, *lane).first().ok_or("no box")?;
            assert!((ring.x - (first.x - RING_PAD)).abs() < EPSILON);
            assert!((ring.y - (first.y - RING_PAD)).abs() < EPSILON);
            assert!((ring.width - (first.width + 2.0 * RING_PAD)).abs() < EPSILON);
            assert!((ring.height - (first.height + 2.0 * RING_PAD)).abs() < EPSILON);
        }
        // The band spans from the top of lane 0 to the bottom of lane 2, passing lane 1.
        let line_top = sheet.lines.first().ok_or("no line")?.top;
        let top = line_top + RULER_HEIGHT;
        assert!((band.rect.y - (top - BAND_PAD)).abs() < EPSILON);
        let spanned = 3.0 * LANE_HEIGHT + 2.0 * LANE_GAP + 2.0 * BAND_PAD;
        assert!((band.rect.height - spanned).abs() < EPSILON);
        Ok(())
    }

    #[test]
    fn a_meeting_band_is_as_wide_as_the_narrowest_box_that_meets() -> TestResult {
        // A quarter and an eighth start together; the eighth is the narrower.
        let tracks = [("X", StepDuration::QUARTER), ("X", StepDuration::EIGHTH)];
        let sheet = sheet_of(&tracks, 1000.0)?;
        let band = sheet
            .shapes
            .iter()
            .find(|shape| matches!(shape.role, Role::Meeting { .. }))
            .ok_or("no meeting")?;
        let narrow = boxes_of(&sheet, 1).first().ok_or("no box")?.width;
        let wide = boxes_of(&sheet, 0).first().ok_or("no box")?.width;
        assert!(narrow < wide);
        assert!((band.rect.width - (narrow + 2.0 * BAND_PAD)).abs() < EPSILON);
        Ok(())
    }

    #[test]
    fn the_band_of_a_meeting_is_drawn_behind_the_boxes_and_its_rings_in_front() -> TestResult {
        let tracks = [("X", StepDuration::QUARTER), ("X", StepDuration::QUARTER)];
        let sheet = sheet_of(&tracks, 1000.0)?;
        let position =
            |wanted: fn(&Role) -> bool| sheet.shapes.iter().position(|s| wanted(&s.role));
        let band = position(|role| matches!(role, Role::Meeting { .. })).ok_or("no band")?;
        let step = position(|role| matches!(role, Role::Step { .. })).ok_or("no step")?;
        let ring = position(|role| matches!(role, Role::MeetingRing { .. })).ok_or("no ring")?;
        assert!(band < step && step < ring);
        Ok(())
    }

    #[test]
    fn dividers_mark_every_repeat_of_a_cell_but_not_the_start() -> TestResult {
        // The cycle is 2 beats. The first lane starts over every beat, so once
        // inside the cycle (at beat 1); the second lane's cell is the cycle.
        let tracks = [("X", StepDuration::QUARTER), ("Xx", StepDuration::QUARTER)];
        let sheet = sheet_of(&tracks, 1000.0)?;
        let at: Vec<(usize, f32)> = sheet
            .shapes
            .iter()
            .filter_map(|shape| match shape.role {
                Role::Restart { lane } => Some((lane, shape.rect.x)),
                _ => None,
            })
            .collect();
        assert_eq!(at, vec![(0, sheet.left + sheet.beat_width)]);
        // A short tick: it starts above its lane, reaches only a little into it, and has no width.
        let tick = sheet
            .shapes
            .iter()
            .find(|shape| matches!(shape.role, Role::Restart { .. }))
            .ok_or("no tick")?;
        let lane_top = sheet.lines.first().ok_or("no line")?.top + RULER_HEIGHT;
        assert!((tick.rect.y - (lane_top - LANE_GAP)).abs() < EPSILON);
        assert!(tick.rect.bottom() < lane_top + LANE_HEIGHT);
        assert!((tick.rect.bottom() - (lane_top + TICK_INSIDE)).abs() < EPSILON);
        assert_eq!(tick.rect.width, 0.0);
        Ok(())
    }

    #[test]
    fn a_lane_without_a_label_gets_an_empty_one() -> TestResult {
        let overview = Overview::new(&pattern(&[("X", StepDuration::QUARTER)])?)?;
        let sheet = layout(
            &overview,
            &LayoutOptions {
                width: 300.0,
                label_width: 40.0,
                header_height: HEADER_HEIGHT,
                labels: Vec::new(),
            },
        );
        let labels: Vec<&Role> = sheet
            .shapes
            .iter()
            .map(|shape| &shape.role)
            .filter(|role| matches!(role, Role::LaneLabel { .. }))
            .collect();
        assert_eq!(
            labels,
            vec![&Role::LaneLabel {
                lane: 0,
                text: String::new()
            }]
        );
        // The header leaves room above the first line.
        assert!(
            (sheet.lines.first().ok_or("no line")?.top - (MARGIN + HEADER_HEIGHT)).abs() < EPSILON
        );
        Ok(())
    }

    #[test]
    fn a_page_too_narrow_for_one_beat_grows() -> TestResult {
        let sheet = sheet_of(&[("X", StepDuration::QUARTER)], 10.0)?;
        assert_eq!(sheet.beats_per_line, 1);
        assert!(sheet.width >= sheet.left + sheet.beat_width + MARGIN - EPSILON);
        assert_inside_and_apart(&sheet);
        Ok(())
    }

    #[test]
    fn the_playhead_wraps_around_the_cycle_and_moves_to_the_next_line() -> TestResult {
        let sheet = sheet_of(
            &[
                ("X", StepDuration::QUARTER),
                ("Xxxx", StepDuration::QUARTER),
            ],
            56.0 + 2.0 * 32.0 + MARGIN,
        )?;
        assert_eq!((sheet.beats_per_line, sheet.cycle), (2, 4.0));
        let first = sheet.playhead(1.5).ok_or("no playhead")?;
        assert_eq!(first.line, 0);
        assert!((first.x - (sheet.left + 1.5 * 32.0)).abs() < EPSILON);
        let line = sheet.lines.first().ok_or("no line")?;
        assert_eq!((first.top, first.bottom), (line.top, line.bottom));
        let second = sheet.playhead(2.5).ok_or("no playhead")?;
        assert_eq!(second.line, 1);
        assert!((second.x - (sheet.left + 0.5 * 32.0)).abs() < EPSILON);
        // After a whole cycle it is back at the start, and a negative time wraps too.
        let again = sheet.playhead(5.5).ok_or("no playhead")?;
        assert_eq!((again.line, again.x), (first.line, first.x));
        assert_eq!(sheet.playhead(-0.5).map(|p| p.line), Some(1));
        assert_eq!(sheet.playhead(f64::NAN), None);
        assert_eq!(sheet.playhead(f64::INFINITY), None);
        Ok(())
    }

    #[test]
    fn there_is_no_playhead_on_an_empty_sheet() {
        let mut sheet = Sheet {
            width: 100.0,
            height: 100.0,
            beat_width: 32.0,
            beats_per_line: 1,
            left: 10.0,
            cycle: 0.0,
            lines: Vec::new(),
            shapes: Vec::new(),
        };
        assert_eq!(sheet.playhead(1.0), None);
        sheet.cycle = 2.0;
        assert_eq!(sheet.playhead(1.0), None);
        assert_eq!(sheet.line_shapes(0), []);
    }

    #[test]
    fn a_hostile_title_cannot_add_anything_to_the_picture() -> TestResult {
        let sheet = sheet_of(&[("X", StepDuration::QUARTER)], 300.0)?;
        let mut hostile = style();
        hostile.title = "</title><script>alert(1)</script>\"'&<\u{0}\u{7}ok\u{FFFF}".to_owned();
        hostile.subtitle = "\" onload=\"evil()\" a='b'\n]]> <!--".to_owned();
        let text = svg(&sheet, &hostile)?;
        let document = roxmltree::Document::parse(&text)?;
        // No element the picture does not make itself.
        let names: std::collections::BTreeSet<&str> = document
            .descendants()
            .filter(roxmltree::Node::is_element)
            .map(|node| node.tag_name().name())
            .collect();
        assert_eq!(
            names.into_iter().collect::<Vec<_>>(),
            vec!["desc", "line", "rect", "svg", "text", "title"]
        );
        let title = document
            .descendants()
            .find(|node| node.has_tag_name("title"))
            .and_then(|node| node.text())
            .ok_or("no title")?;
        // The text arrives as it was, without the characters XML cannot hold.
        assert_eq!(title, "</title><script>alert(1)</script>\"'&<ok");
        // And nothing of it is left unescaped in the file.
        assert!(!text.contains("<script>"));
        assert!(!text.contains("onload=\"evil"));
        assert!(!text.contains('\u{7}'));
        Ok(())
    }

    #[test]
    fn a_hostile_lane_label_is_escaped_too() -> TestResult {
        let overview = Overview::new(&pattern(&[("X", StepDuration::QUARTER)])?)?;
        let mut hostile = options(300.0, 1);
        hostile.labels = vec!["<b>&</b>".to_owned()];
        let text = svg(&layout(&overview, &hostile), &style())?;
        assert!(text.contains("&lt;b&gt;&amp;&lt;/b&gt;"));
        let document = roxmltree::Document::parse(&text)?;
        assert!(
            document
                .descendants()
                .any(|node| node.text() == Some("<b>&</b>"))
        );
        Ok(())
    }

    #[test]
    fn the_file_is_a_well_formed_svg_with_a_view_box() -> TestResult {
        // Three lines of one beat, so that the rules between them are drawn, and a ghost note.
        let tracks = [
            ("Xg.x", StepDuration::SIXTEENTH),
            ("X..", StepDuration::SIXTEENTH),
        ];
        let sheet = sheet_of(&tracks, 56.0 + 40.0 + MARGIN)?;
        assert_eq!(sheet.lines.len(), 3);
        let text = svg(&sheet, &style())?;
        let document = roxmltree::Document::parse(&text)?;
        let root = document.root_element();
        assert_eq!(root.tag_name().name(), "svg");
        assert_eq!(
            root.tag_name().namespace(),
            Some("http://www.w3.org/2000/svg")
        );
        assert_eq!(root.attribute("version"), Some("1.1"));
        let view_box = format!("0 0 {} {}", number(sheet.width), number(sheet.height));
        assert_eq!(root.attribute("viewBox"), Some(view_box.as_str()));
        // Self-contained: nothing is fetched and nothing runs.
        assert!(!text.contains("href"));
        assert!(!text.contains("<script"));
        assert!(!text.contains("@import"));
        // One element for each shape, plus the background, the title and the subtitle.
        let drawn = document
            .descendants()
            .filter(|node| matches!(node.tag_name().name(), "rect" | "line" | "text"))
            .count();
        let meetings = sheet
            .shapes
            .iter()
            .filter(|shape| matches!(shape.role, Role::Meeting { .. }))
            .count();
        assert_eq!(drawn, sheet.shapes.len() + 3);
        assert!(meetings > 0);
        Ok(())
    }

    #[test]
    fn a_lane_past_the_palette_starts_over_and_an_empty_palette_uses_the_text_colour() -> TestResult
    {
        let sheet = sheet_of(
            &[("X", StepDuration::QUARTER), ("X", StepDuration::QUARTER)],
            300.0,
        )?;
        let mut two = style();
        two.lanes = vec![Colour::rgb(1, 2, 3)];
        let text = svg(&sheet, &two)?;
        assert_eq!(text.matches(r##"fill="#010203""##).count(), 2);
        two.lanes = Vec::new();
        let text = svg(&sheet, &two)?;
        assert_eq!(text.matches(r##"rx="3" fill="#000000""##).count(), 2);
        Ok(())
    }

    #[test]
    fn numbers_are_short_and_stable() {
        assert_eq!(number(1.0), "1");
        assert_eq!(number(1.5), "1.5");
        assert_eq!(number(3.456), "3.46");
        assert_eq!(number(-0.001), "0");
        assert_eq!(number(100.0), "100");
    }

    #[test]
    fn a_writer_that_fails_is_reported_whenever_it_fails() -> TestResult {
        /// Takes `left` writes and then fails every one.
        struct Failing {
            left: usize,
        }
        impl Write for Failing {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.left = self
                    .left
                    .checked_sub(1)
                    .ok_or(std::io::Error::other("disk full"))?;
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let tracks = [
            ("Xg.x", StepDuration::SIXTEENTH),
            ("X..", StepDuration::SIXTEENTH),
        ];
        let sheet = sheet_of(&tracks, 56.0 + 4.0 * 40.0 + MARGIN)?;
        let mut failed = 0;
        for left in 0.. {
            let mut writer = Failing { left };
            match write_overview_svg(&mut writer, &sheet, &style()) {
                Ok(()) => break,
                Err(error) => {
                    assert_eq!(error.to_string(), "could not write the SVG file: disk full");
                    failed += 1;
                }
            }
            writer.flush()?;
        }
        // The file takes many writes, and it failed at every one of them.
        assert!(failed > 100);
        Ok(())
    }

    #[test]
    fn rects_know_their_edges() {
        let rect = Rect {
            x: 1.0,
            y: 2.0,
            width: 3.0,
            height: 4.0,
        };
        assert_eq!((rect.right(), rect.bottom()), (4.0, 6.0));
    }

    /// A pattern of tracks with cells of `x` strokes (`length` of them) and the given steps.
    fn strokes(tracks: &[(usize, StepDuration)]) -> Result<Pattern, Box<dyn Error>> {
        let mut built = Vec::new();
        for (length, step) in tracks {
            built.push(Track {
                instrument: Instrument::Kick,
                cell: "x".repeat(*length).parse()?,
                step: *step,
            });
        }
        Ok(Pattern { tracks: built })
    }

    /// Counts the bytes written and keeps none of them.
    struct Counter(usize);

    impl Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The most shapes of any sheet the caps let through, on the export page
    /// and in a narrow panel; see [`MAX_OVERVIEW_BEATS`](syzygy_engine::MAX_OVERVIEW_BEATS).
    const MOST_SHAPES: usize = 60_000;
    /// The same on a page so narrow that it grows to hold one beat per line.
    const MOST_SHAPES_ONE_BEAT_WIDE: usize = 120_000;
    /// The most bytes of SVG on the export page.
    const MOST_SVG_BYTES: usize = 6_000_000;

    #[test]
    fn the_largest_sheet_that_the_caps_let_through_stays_bounded() -> TestResult {
        let sixteenth = StepDuration::SIXTEENTH;
        // At the step cap: 16 tracks whose cells of 16, 25 and 24 steps realign
        // after 1,200 steps, which is 19,200 steps of the 20,000 allowed.
        let at_the_step_cap: Vec<(usize, StepDuration)> = [16, 25, 24]
            .into_iter()
            .cycle()
            .take(16)
            .map(|length| (length, sixteenth))
            .collect();
        // At the beat cap, with the most steps that fit besides: a cycle of
        // exactly 2,000 beats from two tracks of sixteenths and 14 of one
        // step of 2,000 beats.
        let mut at_the_beat_cap = vec![(25, sixteenth), (32, sixteenth)];
        for _ in 0..14 {
            at_the_beat_cap.push((1, StepDuration::new(2000, 1)?));
        }
        // What the app can make: steps of 32 beats ("1 over 32") are the
        // longest, and the cycle is 992 beats.
        let mut with_long_steps: Vec<(usize, StepDuration)> =
            (0..4).map(|_| (32, sixteenth)).collect();
        for _ in 0..12 {
            with_long_steps.push((31, StepDuration::tuplet(1, 32)?));
        }
        let cases = [
            ("step cap", at_the_step_cap, None),
            ("beat cap", at_the_beat_cap, Some(2000)),
            ("long steps", with_long_steps, Some(992)),
        ];
        for (name, tracks, cycle) in cases {
            assert_eq!(tracks.len(), 16, "{name}");
            let overview = Overview::new(&strokes(&tracks)?)?;
            let steps: usize = overview.lanes().iter().map(|lane| lane.steps.len()).sum();
            // The case really is near its cap, so the bound means something.
            assert!(steps >= 15_000, "{name}: {steps} steps");
            if let Some(cycle) = cycle {
                assert_eq!(overview.cycle(), Beats::from_integer(cycle), "{name}");
            }
            for (width, most) in [
                (1000.0, MOST_SHAPES),
                (300.0, MOST_SHAPES),
                (60.0, MOST_SHAPES_ONE_BEAT_WIDE),
            ] {
                let sheet = layout(&overview, &options(width, 16));
                assert!(
                    sheet.shapes().len() <= most,
                    "{name} at {width}: {} shapes",
                    sheet.shapes().len()
                );
                if (width - 1000.0).abs() < EPSILON {
                    let mut size = Counter(0);
                    write_overview_svg(&mut size, &sheet, &style())?;
                    size.flush()?;
                    assert!(size.0 <= MOST_SVG_BYTES, "{name}: {} bytes", size.0);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn the_drawing_constants_are_pinned() {
        assert_eq!(look::STEP_RADIUS, 3.0);
        assert_eq!(look::RING_RADIUS, 4.0);
        assert_eq!(look::BAND_RADIUS, 5.0);
        assert_eq!(look::GRID_WIDTH, 1.0);
        assert_eq!(look::RESTART_WIDTH, 1.5);
        assert_eq!(look::RING_WIDTH, 1.5);
        assert_eq!(look::CYCLE_END_WIDTH, 2.0);
        assert_eq!(look::BAND_STRENGTH, 0.3);
        assert_eq!(look::LANE_LABEL_SIZE, 11.0);
        assert_eq!(look::BEAT_NUMBER_SIZE, 10.0);
        assert_eq!(look::TAIL_HEIGHT_SHARE, 1.0 / 3.0);
        assert_eq!(look::TAIL_STRENGTH, 0.6);
        assert_eq!(look::INAUDIBLE_STRENGTH, 0.5);
        let opacities =
            [Step::Accent, Step::Stroke, Step::Ghost, Step::Rest].map(look::step_opacity);
        assert_eq!(opacities, [1.0, 0.7, 0.35, 0.1]);
    }

    #[test]
    fn the_file_draws_each_shape_the_way_the_constants_say() -> TestResult {
        let tracks = [
            ("Xxg.", StepDuration::QUARTER),
            ("Xxg.", StepDuration::QUARTER),
        ];
        let text = svg(&sheet_of(&tracks, 600.0)?, &style())?;
        let document = roxmltree::Document::parse(&text)?;
        let attribute =
            |node: &roxmltree::Node, name: &str| node.attribute(name).map(str::to_owned);
        // The boxes of the first lane, in time order: accent, stroke, ghost, rest.
        let radius = number(look::STEP_RADIUS);
        let opacities: Vec<String> = document
            .descendants()
            .filter(|node| {
                node.has_tag_name("rect") && node.attribute("rx") == Some(radius.as_str())
            })
            .filter_map(|node| attribute(&node, "fill-opacity"))
            .collect();
        assert_eq!(
            opacities,
            ["1", "0.7", "0.35", "0.1", "1", "0.7", "0.35", "0.1"]
        );
        let rect_with = |rx: f32| {
            let rx = number(rx);
            document
                .descendants()
                .find(|node| node.has_tag_name("rect") && node.attribute("rx") == Some(rx.as_str()))
        };
        let band = rect_with(look::BAND_RADIUS).ok_or("no band")?;
        assert_eq!(
            band.attribute("fill-opacity"),
            Some(number(look::BAND_STRENGTH).as_str())
        );
        let ring = rect_with(look::RING_RADIUS).ok_or("no ring")?;
        assert_eq!(
            ring.attribute("stroke-width"),
            Some(number(look::RING_WIDTH).as_str())
        );
        for (name, size) in [
            ("11", look::LANE_LABEL_SIZE),
            ("10", look::BEAT_NUMBER_SIZE),
        ] {
            assert_eq!(number(size), name);
            assert!(text.contains(&format!(r#"font-size="{name}""#)));
        }
        Ok(())
    }

    /// The lines of the file with this stroke width and opacity: (x1, y1, x2, y2).
    fn lines_with(text: &str, width: f32, opacity: &str) -> Result<Vec<[f32; 4]>, Box<dyn Error>> {
        let document = roxmltree::Document::parse(text)?;
        let width = number(width);
        let mut found = Vec::new();
        for node in document
            .descendants()
            .filter(|node| node.has_tag_name("line"))
        {
            if node.attribute("stroke-width") == Some(width.as_str())
                && node.attribute("stroke-opacity") == Some(opacity)
            {
                let mut corners = [0.0; 4];
                for (corner, name) in corners.iter_mut().zip(["x1", "y1", "x2", "y2"]) {
                    *corner = node.attribute(name).ok_or("no corner")?.parse()?;
                }
                found.push(corners);
            }
        }
        Ok(found)
    }

    /// Where lane `lane` of line `line` starts, from the sheet's own numbers.
    fn lane_top_of(sheet: &Sheet, line: usize, number: usize) -> Result<f32, Box<dyn Error>> {
        let top = sheet.lines().get(line).ok_or("no such line")?.top;
        Ok(top + RULER_HEIGHT + to_f32(number) * (LANE_HEIGHT + LANE_GAP))
    }

    #[test]
    fn every_restart_tick_stands_over_its_own_lane_at_its_own_time() -> TestResult {
        // Lanes of 1, 2 and 3 steps of a beat: the cycle is 6 beats, and the
        // lanes start over 5, 2 and 1 times inside it, in several lines.
        let tracks = [
            ("X", StepDuration::QUARTER),
            ("Xx", StepDuration::QUARTER),
            ("Xxx", StepDuration::QUARTER),
        ];
        let sheet = sheet_of(&tracks, 56.0 + 4.0 * 40.0 + MARGIN)?;
        assert!(sheet.lines().len() > 1);
        let overview = Overview::new(&pattern(&tracks)?)?;
        let mut expected = Vec::new();
        for (lane, steps) in overview.lanes().iter().enumerate() {
            for step in steps
                .steps
                .iter()
                .filter(|s| s.restart && s.start > Beats::from_integer(0))
            {
                let beat = step.start.to_integer();
                let line = usize::try_from(beat / sheet.beats_per_line())?;
                let x = sheet.left()
                    + to_f32_ratio(Beats::from_integer(
                        beat - to_u64(line) * sheet.beats_per_line(),
                    )) * sheet.beat_width();
                expected.push((lane, line, x, lane_top_of(&sheet, line, lane)? - LANE_GAP));
            }
        }
        assert_eq!(expected.len(), 5 + 2 + 1);
        let mut found = Vec::new();
        for (line, _) in sheet.lines().iter().enumerate() {
            for shape in sheet.line_shapes(line) {
                if let Role::Restart { lane } = shape.role {
                    found.push((lane, line, shape.rect.x, shape.rect.y));
                }
            }
        }
        found.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)));
        expected.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)));
        assert_eq!(found.len(), expected.len());
        for (found, expected) in found.iter().zip(&expected) {
            assert_eq!((found.0, found.1), (expected.0, expected.1));
            assert!(
                (found.2 - expected.2).abs() < EPSILON,
                "{found:?} {expected:?}"
            );
            assert!(
                (found.3 - expected.3).abs() < EPSILON,
                "{found:?} {expected:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn every_lane_label_sits_at_its_own_lane_in_every_line() -> TestResult {
        let tracks = [
            ("X", StepDuration::QUARTER),
            ("Xx", StepDuration::QUARTER),
            ("Xxx", StepDuration::QUARTER),
        ];
        let sheet = sheet_of(&tracks, 56.0 + 2.0 * 40.0 + MARGIN)?;
        assert!(sheet.lines().len() > 2);
        for line in 0..sheet.lines().len() {
            let labels: Vec<(usize, &str, Rect)> = sheet
                .line_shapes(line)
                .iter()
                .filter_map(|shape| match &shape.role {
                    Role::LaneLabel { lane, text } => Some((*lane, text.as_str(), shape.rect)),
                    _ => None,
                })
                .collect();
            assert_eq!(labels.len(), 3);
            for (lane, text, rect) in labels {
                assert_eq!(text, format!("Lane {}", lane + 1));
                assert!((rect.y - lane_top_of(&sheet, line, lane)?).abs() < EPSILON);
                assert_eq!(
                    (rect.x, rect.width, rect.height),
                    (MARGIN, 40.0, LANE_HEIGHT)
                );
            }
        }
        // In the file, each lane's text is one lane further down.
        let text = svg(&sheet, &style())?;
        let ys: Vec<f32> = roxmltree::Document::parse(&text)?
            .descendants()
            .filter(|node| node.attribute("font-size") == Some("11"))
            .filter_map(|node| node.attribute("y")?.parse().ok())
            .take(3)
            .collect();
        assert_eq!(ys.len(), 3);
        assert!(ys.windows(2).all(|pair| matches!(
            pair,
            [above, below] if (below - above - (LANE_HEIGHT + LANE_GAP)).abs() < EPSILON
        )));
        Ok(())
    }

    #[test]
    fn the_rule_between_lines_reaches_across_the_beats_of_the_line_below_it() -> TestResult {
        // 15 beats, 4 to a line: the rules are 3 lines of 4, 4 and 3 beats wide.
        let sheet = sheet_of(&showcase(), 56.0 + 4.0 * 40.0 + MARGIN)?;
        let mut rules = Vec::new();
        for line in 1..sheet.lines().len() {
            let rule = sheet
                .line_shapes(line)
                .iter()
                .find(|shape| shape.role == Role::LineRule)
                .ok_or("no rule")?
                .rect;
            let first = sheet.lines().get(line).ok_or("no line")?.first_beat;
            let beats = (first + sheet.beats_per_line()).min(15) - first;
            let right =
                sheet.left() + to_f32_ratio(Beats::from_integer(beats)) * sheet.beat_width();
            assert_eq!((rule.x, rule.height), (MARGIN, 0.0));
            assert!((rule.right() - right).abs() < EPSILON);
            assert!(rule.width > 0.0);
            let top = sheet.lines().get(line).ok_or("no line")?.top;
            assert!((rule.y - (top - LINE_GAP / 2.0)).abs() < EPSILON);
            rules.push(rule);
        }
        assert_eq!(rules.len(), 3);
        // The file draws every one of them as a line with a width.
        let drawn = lines_with(&svg(&sheet, &style())?, look::GRID_WIDTH, "0.25")?;
        assert_eq!(drawn.len(), 3);
        for ([x1, y1, x2, y2], rule) in drawn.iter().zip(&rules) {
            assert!(x2 > x1);
            assert!((y1 - y2).abs() < EPSILON);
            assert!((x2 - rule.right()).abs() < 0.01);
        }
        Ok(())
    }

    #[test]
    fn the_sheet_tells_its_numbers() -> TestResult {
        let sheet = sheet_of(&[("Xx.", StepDuration::QUARTER)], 400.0)?;
        assert_eq!(sheet.width(), 400.0);
        assert!((sheet.height() - 72.0).abs() < EPSILON);
        assert!((sheet.beat_width() - 328.0 / 3.0).abs() < EPSILON);
        assert_eq!(sheet.beats_per_line(), 3);
        assert_eq!(sheet.left(), 56.0);
        assert_eq!(sheet.cycle(), 3.0);
        assert_eq!(sheet.lines().len(), 1);
        assert_eq!(sheet.shapes().len(), sheet.line_shapes(0).len());
        Ok(())
    }

    #[test]
    fn awkward_options_still_give_a_finite_page_and_a_file_without_nan_or_inf() -> TestResult {
        let overview = Overview::new(&pattern(&showcase())?)?;
        let awkward = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -5.0,
            0.0,
            f32::MAX,
        ];
        for width in awkward {
            for label_width in awkward {
                for header_height in awkward {
                    let sheet = layout(
                        &overview,
                        &LayoutOptions {
                            width,
                            label_width,
                            header_height,
                            labels: vec!["a".to_owned()],
                        },
                    );
                    let numbers = [
                        sheet.width(),
                        sheet.height(),
                        sheet.beat_width(),
                        sheet.left(),
                    ];
                    assert!(numbers.iter().all(|number| number.is_finite()));
                    for shape in sheet.shapes() {
                        let rect = shape.rect;
                        assert!(
                            [rect.x, rect.y, rect.width, rect.height]
                                .iter()
                                .all(|number| number.is_finite()),
                            "{shape:?}"
                        );
                    }
                    let text = svg(&sheet, &style())?;
                    assert!(!text.contains("NaN") && !text.contains("inf"));
                }
            }
        }
        // A width that is not a number is the default, and an enormous one is the most.
        let wide = |width| {
            let mut options = options(width, 3);
            options.label_width = 0.0;
            layout(&overview, &options).width()
        };
        assert_eq!(wide(f32::NAN), DEFAULT_PAGE_WIDTH);
        assert_eq!(wide(f32::INFINITY), MAX_PAGE_WIDTH);
        assert_eq!(wide(f32::MAX), MAX_PAGE_WIDTH);
        assert_eq!(
            wide(-3.0),
            MARGIN * 2.0 + 4.0 * 40.0 - 4.0 * 40.0 + 32.0 * 0.0 + 40.0
        );
        Ok(())
    }

    #[test]
    fn steps_of_absurdly_short_duration_do_not_make_an_unbounded_page() -> TestResult {
        // One step of 1/2^64 beat: ten units wide would need a beat of 10^20 units.
        let tiny = StepDuration::new(1, u64::MAX)?;
        let overview = Overview::new(&strokes(&[(1, tiny)])?)?;
        let sheet = layout(&overview, &options(1000.0, 1));
        assert!(sheet.width().is_finite());
        assert!(sheet.width() <= MAX_PAGE_WIDTH + 100.0);
        assert!(
            sheet
                .shapes()
                .iter()
                .all(|shape| shape.rect.right().is_finite())
        );
        Ok(())
    }

    #[test]
    fn numbers_that_are_not_finite_are_written_as_zero() {
        assert_eq!(number(f32::NAN), "0");
        assert_eq!(number(f32::INFINITY), "0");
        assert_eq!(number(f32::NEG_INFINITY), "0");
    }

    fn any_step() -> impl Strategy<Value = Step> {
        prop_oneof![
            Just(Step::Rest),
            Just(Step::Ghost),
            Just(Step::Stroke),
            Just(Step::Accent),
        ]
    }

    /// (cell, strokes, beats) of one track.
    type Spec = (Vec<Step>, u64, u64);

    fn cell(length: impl Strategy<Value = usize>) -> impl Strategy<Value = Vec<Step>> {
        length.prop_flat_map(|length| proptest::collection::vec(any_step(), length..=length))
    }

    /// Patterns over the app's whole range: up to 16 tracks, cells of 1 to 32
    /// steps, tuplets n over m with both in 1 to 32 (so steps of up to 32
    /// beats). The wild ones mostly take too long to realign and are refused;
    /// the tame ones, with cells of divisors of 96, mostly are not. The two
    /// small families pack short and long steps into a few beats, so pieces
    /// that span several lines are common.
    fn specs() -> impl Strategy<Value = Vec<Spec>> {
        let friendly = proptest::sample::select(vec![1_usize, 2, 3, 4, 6, 8, 12, 16, 24, 32]);
        prop_oneof![
            3 => proptest::collection::vec((cell(friendly), 1_u64..=32, 1_u64..=4), 1..=16),
            1 => proptest::collection::vec((cell(1_usize..=32), 1_u64..=32, 1_u64..=32), 1..=16),
            2 => proptest::collection::vec((cell(1_usize..=6), 1_u64..=3, 1_u64..=32), 1..=4),
        ]
    }

    /// `x` of `time` on the line it falls in, from the sheet's numbers, and that line.
    fn place(sheet: &Sheet, time: Beats) -> (usize, f32) {
        let beat = time.floor().to_integer();
        let line = usize::try_from(beat / sheet.beats_per_line()).unwrap_or(usize::MAX);
        let into = ratio_to_f64(time) - to_f64(to_u64(line) * sheet.beats_per_line());
        (line, sheet.left() + narrow(into) * sheet.beat_width())
    }

    /// No two boxes of a lane overlap, the attacks are the strokes of the
    /// lane, and the pieces of each step add up to the step.
    fn check_pieces(
        overview: &Overview,
        sheet: &Sheet,
        pieces: &[Vec<Part>],
    ) -> Result<(), TestCaseError> {
        for (own, steps) in pieces.iter().zip(overview.lanes()) {
            let mut next = own.iter();
            for (before, after) in own.iter().zip(own.iter().skip(1)) {
                // A tail is thinner than a box, so lines are told apart by the lane's height.
                let same_line = (before.rect.y - after.rect.y).abs() < LANE_HEIGHT;
                prop_assert!(!same_line || before.rect.right() <= after.rect.x + EPSILON);
            }
            // Boxes that are attacks are one for each stroke of the lane.
            let attacks = own
                .iter()
                .filter(|part| !part.piece.is_tail() && part.kind.is_sounding())
                .count();
            let strokes = steps
                .steps
                .iter()
                .filter(|step| step.kind.is_sounding())
                .count();
            prop_assert_eq!(attacks, strokes);
            // A tail is thin and a box is not; a piece that runs on reaches the end of its line.
            for part in own {
                let tail = part.rect.height < LANE_HEIGHT - EPSILON;
                prop_assert_eq!(tail, part.piece.is_tail());
            }
            for step in &steps.steps {
                let first = step.start.floor().to_integer() / sheet.beats_per_line();
                let last = ceil_beats(step.start + step.duration).saturating_sub(1)
                    / sheet.beats_per_line();
                let mut sum = 0.0_f32;
                for line in first..=last {
                    let part = next
                        .next()
                        .ok_or(TestCaseError::fail("a piece is missing"))?;
                    // Which piece it is follows from where its line is among the lines of the step.
                    let wanted = if first == last {
                        Piece::Whole
                    } else if line == first {
                        Piece::First
                    } else if line == last {
                        Piece::Last
                    } else {
                        Piece::Middle
                    };
                    prop_assert_eq!(part.piece, wanted);
                    prop_assert_eq!(part.kind, step.kind);
                    // Only the piece in the last line has a gap at its right.
                    sum += if line < last {
                        part.rect.width
                    } else {
                        full_width(part.rect.width)
                    };
                }
                let wanted = to_f32_ratio(step.duration) * sheet.beat_width();
                let close = (sum - wanted).abs() <= 0.05 + wanted * 1e-4;
                prop_assert!(close, "{sum} against {wanted}");
            }
            prop_assert!(next.next().is_none());
        }
        Ok(())
    }

    /// Every property of a sheet laid out from `overview`, `lanes` lanes wide.
    fn check_sheet(overview: &Overview, sheet: &Sheet) -> Result<(), TestCaseError> {
        let lanes = overview.lanes().len();
        // Everything is on the page.
        for shape in sheet.shapes() {
            let rect = shape.rect;
            prop_assert!(rect.x >= 0.0 && rect.y >= 0.0);
            prop_assert!(rect.right() <= sheet.width() + EPSILON);
            prop_assert!(rect.bottom() <= sheet.height() + EPSILON);
        }
        // No two boxes of a lane overlap, and the pieces of each step add up to the step.
        // The pieces of each lane, in order.
        let mut pieces: Vec<Vec<Part>> = vec![Vec::new(); lanes];
        for shape in sheet.shapes() {
            if let Role::Step { lane, kind, piece } = shape.role {
                pieces
                    .get_mut(lane)
                    .ok_or(TestCaseError::fail("lane"))?
                    .push(Part {
                        piece,
                        kind,
                        rect: shape.rect,
                    });
            }
        }
        check_pieces(overview, sheet, &pieces)?;
        // Every meeting is drawn once, as a band and a ring for each lane, at the x of its strokes.
        let bands: Vec<(usize, &Shape)> = (0..sheet.lines().len())
            .flat_map(|line| {
                sheet
                    .line_shapes(line)
                    .iter()
                    .filter(|shape| matches!(shape.role, Role::Meeting { .. }))
                    .map(move |shape| (line, shape))
                    .collect::<Vec<_>>()
            })
            .collect();
        prop_assert_eq!(bands.len(), overview.meetings().len());
        for (meeting, (line, band)) in overview.meetings().iter().zip(&bands) {
            let (expected_line, x) = place(sheet, meeting.time);
            prop_assert_eq!(*line, expected_line);
            prop_assert_eq!(
                &band.role,
                &Role::Meeting {
                    lanes: meeting.lanes.clone()
                }
            );
            prop_assert!((band.rect.x + BAND_PAD - x).abs() < EPSILON);
            for &lane in &meeting.lanes {
                let ring = sheet.line_shapes(*line).iter().find(|shape| {
                    shape.role == Role::MeetingRing { lane }
                        && (shape.rect.x + RING_PAD - x).abs() < EPSILON
                });
                prop_assert!(ring.is_some(), "no ring for lane {lane} at {x}");
            }
        }
        // A ring is round a box that is an attack, never a tail.
        for shape in sheet.shapes() {
            if let Role::MeetingRing { lane } = shape.role {
                let own = pieces.get(lane).ok_or(TestCaseError::fail("lane"))?;
                let round = own.iter().find(|part| {
                    (part.rect.x - RING_PAD - shape.rect.x).abs() < EPSILON
                        && (part.rect.y - RING_PAD - shape.rect.y).abs() < EPSILON
                });
                prop_assert!(round.is_some_and(|part| !part.piece.is_tail()));
            }
        }
        // The cycle ends once, at the end of the last line.
        let ends: Vec<&Shape> = sheet
            .shapes()
            .iter()
            .filter(|shape| shape.role == Role::CycleEnd)
            .collect();
        prop_assert_eq!(ends.len(), 1);
        let end = ends.first().ok_or(TestCaseError::fail("no end"))?;
        let last = sheet.lines().len() - 1;
        let beats = ceil_beats(overview.cycle());
        let into = ratio_to_f64(overview.cycle()) - to_f64(to_u64(last) * sheet.beats_per_line());
        prop_assert!(beats > last as u64 * sheet.beats_per_line());
        prop_assert!(
            (end.rect.x - (sheet.left() + narrow(into) * sheet.beat_width())).abs() < EPSILON
        );
        Ok(())
    }

    /// A piece of a step, as the property reads it.
    #[derive(Clone)]
    struct Part {
        piece: Piece,
        kind: Step,
        rect: Rect,
    }

    /// The width a step piece had before the gap at its right was taken off.
    fn full_width(width: f32) -> f32 {
        if width >= 3.0 * STEP_GAP {
            width + STEP_GAP
        } else {
            width * 4.0 / 3.0
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(96))]

        #[test]
        fn any_accepted_pattern_makes_a_sheet_that_is_sound(
            specs in specs(),
            width in 60.0_f32..1500.0,
        ) {
            let mut tracks = Vec::new();
            for (steps, strokes, beats) in &specs {
                tracks.push(Track {
                    instrument: Instrument::Snare,
                    cell: Cell::new(steps.clone())?,
                    step: StepDuration::tuplet(*strokes, *beats)?,
                });
            }
            // Refusals are the engine's business (and tested there); here only what is accepted.
            let Ok(overview) = Overview::new(&Pattern { tracks }) else {
                return Ok(());
            };
            let sheet = layout(&overview, &options(width, specs.len()));
            check_sheet(&overview, &sheet)?;
        }
    }

    /// A snare in "3 over 4" (21 strokes, a step of 4/3 beat) against a kick in
    /// quarters: 28 beats, 7 meetings, and steps that cross the end of a line.
    fn three_over_four() -> Result<[(&'static str, StepDuration); 2], Box<dyn Error>> {
        Ok([
            ("Xxx", StepDuration::tuplet(3, 4)?),
            ("Xxxxxxx", StepDuration::QUARTER),
        ])
    }

    /// The attack boxes (whole steps and first pieces, of strokes) of `lane`.
    fn attacks(sheet: &Sheet, lane: usize) -> Vec<Rect> {
        sheet
            .shapes()
            .iter()
            .filter_map(|shape| match shape.role {
                Role::Step {
                    lane: of,
                    piece: Piece::Whole | Piece::First,
                    kind,
                } if of == lane && kind.is_sounding() => Some(shape.rect),
                _ => None,
            })
            .collect()
    }

    /// The tails (the pieces after the first) of `lane`.
    fn tails(sheet: &Sheet, lane: usize) -> Vec<Rect> {
        sheet
            .shapes()
            .iter()
            .filter_map(|shape| match shape.role {
                Role::Step {
                    lane: of,
                    piece: Piece::Middle | Piece::Last,
                    ..
                } if of == lane => Some(shape.rect),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn lines_are_balanced_and_no_line_is_left_with_a_single_beat() -> TestResult {
        // 28 beats of 32 units at least: a line of 940 units holds 27, so 14 and 14, not 27 and 1.
        let sheet = sheet_of(&three_over_four()?, 940.0)?;
        assert_eq!((sheet.lines().len(), sheet.beats_per_line()), (2, 14));
        let firsts: Vec<u64> = sheet.lines().iter().map(|line| line.first_beat).collect();
        assert_eq!(firsts, vec![0, 14]);
        // The beats are stretched to fill a full line.
        assert!(
            (sheet.left() + 14.0 * sheet.beat_width() - (sheet.width() - MARGIN)).abs() < EPSILON
        );
        // Wide enough for all of it, it is one line.
        assert_eq!(sheet_of(&three_over_four()?, 1100.0)?.lines().len(), 1);
        Ok(())
    }

    #[test]
    fn a_step_cut_at_the_end_of_a_line_runs_on_and_goes_on_as_a_thin_tail() -> TestResult {
        for width in [940.0, 700.0, 300.0] {
            let sheet = sheet_of(&three_over_four()?, width)?;
            // 21 snare strokes, each one attack box, however many lines cut them.
            assert_eq!(attacks(&sheet, 0).len(), 21, "{width}");
            assert_eq!(attacks(&sheet, 1).len(), 28, "{width}");
            let cut = tails(&sheet, 0);
            assert!(!cut.is_empty(), "{width}");
            for tail in &cut {
                // A bar along the middle of the lane, a third as tall as a box, and at the start of a line.
                assert!((tail.height - LANE_HEIGHT * look::TAIL_HEIGHT_SHARE).abs() < EPSILON);
                assert!((tail.x - sheet.left()).abs() < EPSILON);
                let lane_top = sheet
                    .lines()
                    .iter()
                    .map(|line| line.top + RULER_HEIGHT)
                    .find(|top| {
                        (tail.y + tail.height / 2.0 - (top + LANE_HEIGHT / 2.0)).abs() < EPSILON
                    });
                assert!(
                    lane_top.is_some(),
                    "{width}: the tail is not centred in its lane"
                );
            }
            // The piece before a tail reaches the edge of its line with no gap, and has no ring, band or tick.
            let line_end = sheet.left()
                + to_f32(usize::try_from(sheet.beats_per_line())?) * sheet.beat_width();
            let running = sheet
                .shapes()
                .iter()
                .filter(|shape| {
                    matches!(
                        shape.role,
                        Role::Step {
                            piece: Piece::First | Piece::Middle,
                            lane: 0,
                            ..
                        }
                    )
                })
                .count();
            assert_eq!(running, cut.len(), "{width}");
            let reaching = attacks(&sheet, 0)
                .iter()
                .filter(|rect| (rect.right() - line_end).abs() < EPSILON)
                .count();
            assert_eq!(reaching, cut.len(), "{width}");
            // The meetings are those of the pattern, and none is drawn at a tail.
            let meetings = sheet
                .shapes()
                .iter()
                .filter(|shape| matches!(shape.role, Role::Meeting { .. }))
                .count();
            assert_eq!(meetings, 7, "{width}");
            // On the last beat only the kick has an attack: the snare's last step began before it.
            let last = sheet.lines().last().ok_or("no line")?;
            let beat_x = sheet.left()
                + to_f32(usize::try_from(
                    Overview::new(&pattern(&three_over_four()?)?)?
                        .cycle()
                        .to_integer()
                        - 1
                        - last.first_beat,
                )?) * sheet.beat_width();
            let in_last_beat = |lane: usize| {
                attacks(&sheet, lane)
                    .iter()
                    .filter(|rect| rect.x >= beat_x - EPSILON && rect.y > last.top)
                    .count()
            };
            assert_eq!((in_last_beat(0), in_last_beat(1)), (0, 1), "{width}");
        }
        // With no line break there is nothing to cut.
        let whole = sheet_of(&three_over_four()?, 1100.0)?;
        assert_eq!(attacks(&whole, 0).len(), 21);
        assert_eq!(tails(&whole, 0), []);
        Ok(())
    }

    #[test]
    fn the_file_draws_a_tail_as_a_plain_bar_and_a_run_on_as_a_square_ended_shape() -> TestResult {
        let sheet = sheet_of(&three_over_four()?, 940.0)?;
        let mut look_of_it = style();
        look_of_it.lanes = vec![Colour::rgb(255, 0, 0), Colour::rgb(0, 0, 255)];
        let text = svg(&sheet, &look_of_it)?;
        let document = roxmltree::Document::parse(&text)?;
        let red = |node: &roxmltree::Node| node.attribute("fill") == Some("#ff0000");
        let height = number(LANE_HEIGHT);
        // Attacks of the snare: boxes of the lane's height, rounded or (where they run on) a path.
        let boxes = document
            .descendants()
            .filter(|node| {
                node.has_tag_name("rect")
                    && red(node)
                    && node.attribute("height") == Some(height.as_str())
            })
            .count();
        let runs_on = document
            .descendants()
            .filter(|node| node.has_tag_name("path") && red(node))
            .count();
        assert_eq!((boxes, runs_on), (20, 1));
        // The tail is a bar with no rounding, a third as tall, and fainter.
        let bars: Vec<_> = document
            .descendants()
            .filter(|node| {
                node.has_tag_name("rect") && red(node) && node.attribute("rx") == Some("0")
            })
            .collect();
        assert_eq!(bars.len(), 1);
        let bar = bars.first().ok_or("no tail")?;
        assert_eq!(
            bar.attribute("height"),
            Some(number(LANE_HEIGHT * look::TAIL_HEIGHT_SHARE).as_str())
        );
        let opacity: f32 = bar.attribute("fill-opacity").ok_or("no opacity")?.parse()?;
        assert!((opacity - 0.6 * look::step_opacity(Step::Stroke)).abs() < 0.01);
        Ok(())
    }

    #[test]
    fn a_lane_that_is_not_heard_is_drawn_fainter_in_the_same_places() -> TestResult {
        let tracks = [("Xx", StepDuration::QUARTER), ("Xx", StepDuration::QUARTER)];
        let sheet = sheet_of(&tracks, 600.0)?;
        let loud = svg(&sheet, &style())?;
        let mut quiet_style = style();
        quiet_style.audible = vec![false, true];
        let quiet = svg(&sheet, &quiet_style)?;
        assert_ne!(loud, quiet);
        // The same, once the strengths are taken out: nothing moved, nothing was added.
        let without_strengths = |text: &str| -> Result<Vec<String>, Box<dyn Error>> {
            let document = roxmltree::Document::parse(text)?;
            Ok(document
                .descendants()
                .filter(roxmltree::Node::is_element)
                .map(|node| {
                    let attributes: Vec<String> = node
                        .attributes()
                        .filter(|attribute| !attribute.name().ends_with("-opacity"))
                        .map(|attribute| format!("{}={}", attribute.name(), attribute.value()))
                        .collect();
                    format!(
                        "{} {attributes:?} {:?}",
                        node.tag_name().name(),
                        node.text()
                    )
                })
                .collect())
        };
        assert_eq!(without_strengths(&loud)?, without_strengths(&quiet)?);
        // Lane 0 only: its boxes keep half their strength, its two rings and its label are marked.
        assert_eq!(
            quiet
                .matches(r#"stroke-width="1.5" stroke-opacity="0.5"/>"#)
                .count(),
            2
        );
        assert_eq!(
            quiet.matches(r#"fill-opacity="0.5">Lane 1</text>"#).count(),
            1
        );
        assert_eq!(quiet.matches(">Lane 2</text>").count(), 1);
        assert!(!quiet.contains(r#"fill-opacity="0.5">Lane 2"#));
        // The accent of the dimmed lane is half, of the heard lane full.
        assert!(quiet.contains(r##"fill="#ff0000" fill-opacity="0.5""##));
        assert!(quiet.contains(r##"fill="#ff0000" fill-opacity="1""##));
        // The bands of the meetings are what they were.
        assert_eq!(
            loud.matches(r#"rx="5""#).count(),
            quiet.matches(r#"rx="5""#).count()
        );
        Ok(())
    }
}
