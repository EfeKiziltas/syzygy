//! The overview as a picture: where everything goes on the page, and the same
//! page written as an SVG file.
//!
//! [`layout`] is the only place where exact musical time becomes coordinates.
//! It makes a [`Sheet`]: a page size and a flat list of [`Shape`]s, each with a
//! [`Role`] and a rectangle but no colour. [`write_overview_svg`] and the
//! window both draw that one sheet, each in its own colours, so the file and
//! the window cannot disagree about where anything is, except that each moves it
//! to its own whole pixels.

mod svg;

use std::ops::Range;

use syzygy_engine::{Beats, LaneStep, Meeting, Overview, Step};

pub use svg::{Colour, SheetStyle, write_overview_svg};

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

    /// Simultaneous strokes can have different lengths. Line the diamonds
    /// up at the start of the rings, inside even the shortest piece.
    #[must_use]
    pub fn diamond(self) -> Self {
        let side = self.width.min(8.0);
        Self {
            x: self.x,
            y: self.y - 1.0,
            width: side,
            height: side,
        }
    }

    /// The slash at the foot of a hi-hat ring. A conflict diamond can sit above it.
    #[must_use]
    pub fn slash(self) -> Self {
        let side = self.width.min(7.0);
        Self {
            x: self.x,
            y: self.bottom() - side,
            width: side,
            height: side,
        }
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

    /// The rectangle moved to whole units, with a size in whole units. Two of the
    /// same size stay the same size. What has a size keeps at least one unit of it.
    fn on_whole_units(self) -> Self {
        let whole = |size: f32| {
            if size > 0.0 {
                size.round().max(1.0)
            } else {
                0.0
            }
        };
        Self {
            x: self.x.round(),
            y: self.y.round(),
            width: whole(self.width),
            height: whole(self.height),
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
    /// The corner radius of the ring round a box that meets another, at its outer edge.
    pub const RING_RADIUS: f32 = 4.0;
    /// The corner radius of the band behind a meeting.
    pub const BAND_RADIUS: f32 = 5.0;
    /// The width of the beat lines and of the rules between lines.
    pub const GRID_WIDTH: f32 = 1.0;
    /// The width of the ring round a box that meets another.
    pub const RING_WIDTH: f32 = 1.5;
    /// Width of a hi-hat slash.
    pub const SLASH_WIDTH: f32 = 2.0;
    /// Total width including the contrasting outline.
    pub const SLASH_OUTLINE: f32 = 4.0;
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
    /// A ring around the box of one lane that takes part in a meeting. The
    /// rectangle is its outer edge: all of its width is drawn inside.
    MeetingRing {
        /// The lane, counted from 0 in track order.
        lane: usize,
        /// One or more limb conflicts affect this stroke. Add a diamond
        /// in [`Rect::diamond`] at the top of its ring.
        conflict: bool,
        /// A tighter hi-hat stroke is written at this exact time. Like the
        /// meeting itself, this stays on the page even when a track is muted.
        looser_hat: bool,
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
    cycle: Beats,
    lines: Vec<Line>,
    shapes: Vec<Shape>,
    has_hat_slash: bool,
}

impl Sheet {
    /// The key to the hi-hat marks, only on pages that use them.
    #[must_use]
    pub fn hat_legend(&self) -> Option<&'static str> {
        self.has_hat_slash
            .then_some("A slash marks a hi-hat stroke that a tighter stroke can silence.")
    }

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
        ratio_to_f64(self.cycle)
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
        if !beats.is_finite() || *self.cycle.numer() == 0 {
            return None;
        }
        // A rounded cycle length accumulates error on each repeat.
        // Wrap the nearest whole subdivision first, then put back the
        // distance from it. This keeps even the float just before an
        // exact boundary on the previous line.
        let units = to_f64(*self.cycle.denom());
        let nearest = (beats * units).round();
        let within = if units > 1.0 && nearest.is_finite() {
            let offset = beats - nearest / units;
            let phase = nearest.rem_euclid(to_f64(*self.cycle.numer())) / units;
            (phase + offset).rem_euclid(self.cycle())
        } else {
            beats.rem_euclid(self.cycle())
        };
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

/// Lays `overview` out on a page.
///
/// The width of a beat is at least what makes the shortest step
/// 10 units wide (and at least 32 units). Lines hold whole beats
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
        has_hat_slash: false,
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
        cycle: overview.cycle(),
        lines,
        shapes,
        has_hat_slash: builder.has_hat_slash,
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
/// bands of meetings, the steps, the rings and end of the cycle, and the text.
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
    has_hat_slash: bool,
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

    /// Finds every shape of the sheet. Each step and meeting is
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
            self.place_meeting(meeting);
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

    /// Adds the pieces of one step, one for each line it lies in.
    fn place_step(&mut self, lane: usize, step: &LaneStep) {
        let finish = step.start + step.duration;
        let first = self.line_of(step.start);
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

    fn place_meeting(&mut self, meeting: &Meeting) {
        let line = self.line_of(meeting.time);
        let boxes = self.boxes_meeting(meeting, line);
        // From the leftmost and topmost box to the lowest, as wide as the narrowest.
        let (mut left, mut top, mut bottom, mut narrow) = (f32::MAX, f32::MAX, 0.0_f32, f32::MAX);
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
        let conflicts = self.overview.conflicts();
        let first = conflicts.partition_point(|c| c.time < meeting.time);
        let here = conflicts
            .iter()
            .skip(first)
            .take_while(|c| c.time == meeting.time);
        let lanes = self.overview.lanes();
        let hat = |index: usize| lanes.get(index)?.part.hat();
        let tightest = meeting.lanes.iter().filter_map(|&lane| hat(lane)).min();
        for (lane, rect) in boxes {
            let conflict = here.clone().any(|c| c.lanes.contains(&lane));
            let looser_hat =
                tightest.is_some_and(|tighter| hat(lane).is_some_and(|own| own > tighter));
            self.has_hat_slash |= looser_hat;
            let role = Role::MeetingRing {
                lane,
                conflict,
                looser_hat,
            };
            self.add(line, Layer::Marks, role, rect.grown(RING_PAD));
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

/// A time in beats rounded up to a whole number of beats.
///
/// Done by hand because `Ratio::ceil` overflows when numerator and denominator are both large.
fn ceil_beats(value: Beats) -> u64 {
    value.numer().div_ceil(*value.denom())
}

/// A time in beats as `f64`, for drawing only. Beyond the 2^53 that an `f64`
/// holds exactly it is rounded, which no drawing can show.
#[expect(clippy::cast_precision_loss)]
const fn ratio_to_f64(value: Beats) -> f64 {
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
mod layout_tests;

#[cfg(test)]
mod svg_tests;

#[cfg(test)]
mod test_support;
