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
pub const MARGIN: f32 = 16.0;

/// The room [`LayoutOptions::header_height`] leaves for the title and subtitle of a file.
pub const HEADER_HEIGHT: f32 = 56.0;

/// The narrowest a step may be drawn, in units. The width of a beat is chosen
/// so that the shortest step of the pattern is at least this wide.
pub const MIN_STEP_WIDTH: f32 = 10.0;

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
}

/// What a [`Shape`] stands for. The role says what to draw, not in which colour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    /// One step (or, where a step crosses the end of a line, one piece of it)
    /// of a lane. The rectangle is as wide as the step lasts, less a small gap.
    Step {
        /// The lane, counted from 0 in track order.
        lane: usize,
        /// The strength of the step; [`Step::Rest`] for a rest.
        kind: Step,
        /// This piece continues a step from the end of the line before.
        continued: bool,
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
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    /// The width of the page.
    pub width: f32,
    /// The height of the page.
    pub height: f32,
    /// The width of one beat.
    pub beat_width: f32,
    /// How many beats a line holds (the last may hold fewer).
    pub beats_per_line: u64,
    /// The left edge of the beats on every line.
    pub left: f32,
    /// The length of the cycle in beats, for placing a playhead.
    pub cycle: f64,
    /// The lines, from the top.
    pub lines: Vec<Line>,
    /// Every shape. Within a line they are in the order to draw them: the
    /// ones drawn first are at the bottom.
    pub shapes: Vec<Shape>,
}

impl Sheet {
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
    /// The title, which is also the name of the picture for screen readers.
    pub title: String,
    /// A line under the title.
    pub subtitle: String,
}

/// Lays `overview` out on a page.
///
/// The width of a beat is at least what makes the shortest step
/// [`MIN_STEP_WIDTH`] wide (and at least 32 units). Lines hold as many whole
/// beats as fit in the width, and break only on a beat. A beat is then
/// stretched so that a full line fills the width exactly (a cycle that fits
/// on one line fills it too), by at most four times, so a short cycle is not
/// spread absurdly. The last line, if shorter, keeps the same scale. A step that
/// crosses the end of a line is cut there: each piece lies in its own line,
/// and the second is marked as continued.
///
/// Every position is worked out from the exact time of the step, so two
/// strokes at the same time are at the same `x`, to the last bit.
#[must_use]
pub fn layout(overview: &Overview, options: &LayoutOptions) -> Sheet {
    let shortest = overview
        .lanes
        .iter()
        .flat_map(|lane| lane.steps.iter().map(|step| step.duration))
        .min()
        .unwrap_or(Beats::from_integer(1));
    let narrowest = (MIN_STEP_WIDTH / to_f32_ratio(shortest)).max(MIN_BEAT_WIDTH);
    let left = MARGIN + options.label_width;
    let width = options.width.max(left + narrowest + MARGIN);
    let room = width - left - MARGIN;
    let beats_per_line = to_u64(floor_index(f64::from(room / narrowest))).max(1);
    let total_beats = overview.cycle.ceil().to_integer();
    // A full line fills the room, within reason: a cycle of one beat is not stretched across the page.
    let beat_width = (room / to_f32(usize::try_from(beats_per_line.min(total_beats)).unwrap_or(1)))
        .min(narrowest * MAX_STRETCH);
    let line_count = usize::try_from(total_beats.div_ceil(beats_per_line)).unwrap_or(usize::MAX);
    let line_height = RULER_HEIGHT + to_f32(overview.lanes.len()) * (LANE_HEIGHT + LANE_GAP);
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
    let mut placed = builder.placed;
    placed.sort_by_key(|(line, layer, _)| (*line, *layer));
    let mut placed = placed.into_iter().peekable();
    let mut shapes = Vec::new();
    let mut lines = Vec::new();
    for number in 0..line_count {
        let first = shapes.len();
        while let Some((_, _, shape)) = placed.next_if(|(line, _, _)| *line == number) {
            shapes.push(shape);
        }
        let top = line_top(options, line_height, number);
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
        cycle: ratio_to_f64(overview.cycle),
        lines,
        shapes,
    }
}

/// The top of line number `line`.
fn line_top(options: &LayoutOptions, line_height: f32, line: usize) -> f32 {
    MARGIN + options.header_height + to_f32(line) * (line_height + LINE_GAP)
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
    options: &'a LayoutOptions,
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
        self.left + to_f32_ratio(time - self.line_start(line)) * self.beat_width
    }

    /// The top of `lane` in `line`.
    fn lane_top(&self, number: usize, lane: usize) -> f32 {
        line_top(self.options, self.line_height, number)
            + RULER_HEIGHT
            + to_f32(lane) * (LANE_HEIGHT + LANE_GAP)
    }

    /// Adds a shape to a layer of `line`.
    fn add(&mut self, line: usize, layer: Layer, role: Role, rect: Rect) {
        self.placed.push((line, layer, Shape { role, rect }));
    }

    /// Finds every shape of the sheet. Each step, divider and meeting is
    /// looked at once, however many lines there are.
    fn place(&mut self, total_beats: u64) {
        let cycle = self.overview.cycle;
        let ruler = RULER_HEIGHT;
        for line in 0..self.line_count {
            let top = line_top(self.options, self.line_height, line);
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
            for lane in 0..self.overview.lanes.len() {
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
            let top = line_top(self.options, self.line_height, line);
            let x = self.x(line, Beats::from_integer(beat));
            let rect = Rect {
                x,
                y: top + ruler,
                width: 0.0,
                height: self.line_height - ruler,
            };
            self.add(line, Layer::Grid, Role::BeatLine, rect);
            let rect = Rect {
                x: x + BEAT_NUMBER_INDENT,
                y: top,
                width: BEAT_NUMBER_WIDTH,
                height: ruler,
            };
            self.add(line, Layer::Text, Role::BeatNumber { beat: beat + 1 }, rect);
        }
        for (lane, steps) in self.overview.lanes.iter().enumerate() {
            for step in &steps.steps {
                self.place_step(lane, step);
            }
        }
        for meeting in &self.overview.meetings {
            let line = self.line_of(meeting.time);
            let boxes = self.boxes_meeting(meeting, line);
            let left = boxes
                .iter()
                .map(|(_, rect)| rect.x)
                .fold(f32::MAX, f32::min);
            let top = boxes
                .iter()
                .map(|(_, rect)| rect.y)
                .fold(f32::MAX, f32::min);
            let bottom = boxes
                .iter()
                .map(|(_, rect)| rect.bottom())
                .fold(0.0, f32::max);
            let narrow = boxes
                .iter()
                .map(|(_, rect)| rect.width)
                .fold(f32::MAX, f32::min);
            let band = Rect {
                x: left - BAND_PAD,
                y: top - BAND_PAD,
                width: narrow + 2.0 * BAND_PAD,
                height: bottom - top + 2.0 * BAND_PAD,
            };
            let role = Role::Meeting {
                lanes: meeting.lanes.clone(),
            };
            self.add(line, Layer::Band, role, band);
            for (lane, rect) in boxes {
                let ring = Rect {
                    x: rect.x - RING_PAD,
                    y: rect.y - RING_PAD,
                    width: rect.width + 2.0 * RING_PAD,
                    height: rect.height + 2.0 * RING_PAD,
                };
                self.add(line, Layer::Marks, Role::MeetingRing { lane }, ring);
            }
        }
        // The cycle ends on the last line, where everything is at its first step again.
        let last = self.line_count.saturating_sub(1);
        let rect = Rect {
            x: self.x(last, cycle),
            y: line_top(self.options, self.line_height, last) + ruler,
            width: 0.0,
            height: self.line_height - ruler,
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
            let rect = self.piece(lane, current, step.start, finish);
            let role = Role::Step {
                lane,
                kind: step.kind,
                continued: current > first,
            };
            self.add(current, Layer::Steps, role, rect);
            if finish <= self.line_start(current + 1) {
                break;
            }
            current += 1;
        }
    }

    /// The box of the part of a step, from `start` to `finish`, that lies in line `number`.
    fn piece(&self, lane: usize, number: usize, start: Beats, finish: Beats) -> Rect {
        let begin = start.max(self.line_start(number));
        let end = finish.min(self.line_start(number + 1));
        let full = to_f32_ratio(end - begin) * self.beat_width;
        Rect {
            x: self.x(number, begin),
            y: self.lane_top(number, lane),
            width: full - STEP_GAP.min(full / 4.0),
            height: LANE_HEIGHT,
        }
    }

    /// The boxes in line `number` of the strokes that make up `meeting`, with their lanes.
    fn boxes_meeting(&self, meeting: &Meeting, number: usize) -> Vec<(usize, Rect)> {
        meeting
            .lanes
            .iter()
            .filter_map(|&lane| {
                let steps = &self.overview.lanes.get(lane)?.steps;
                let step = steps.get(steps.partition_point(|step| step.start < meeting.time))?;
                Some((
                    lane,
                    self.piece(lane, number, step.start, step.start + step.duration),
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
        Role::Step { lane, kind, .. } => {
            let colour = style
                .lanes
                .get(lane % style.lanes.len().max(1))
                .unwrap_or(&style.text);
            writeln!(
                w,
                r#"<rect x="{x}" y="{y}" width="{}" height="{}" rx="3" fill="{}" fill-opacity="{}"/>"#,
                number(rect.width),
                number(rect.height),
                colour.hex(),
                number(step_opacity(*kind))
            )
        }
        Role::Restart { .. } => vertical(w, text, 1.5, 0.55),
        Role::BeatLine => vertical(w, text, 1.0, 0.18),
        Role::CycleEnd => vertical(w, text, 2.0, 0.9),
        Role::Meeting { .. } => writeln!(
            w,
            r#"<rect x="{x}" y="{y}" width="{}" height="{}" rx="5" fill="{}" fill-opacity="0.3"/>"#,
            number(rect.width),
            number(rect.height),
            style.highlight.hex()
        ),
        Role::MeetingRing { .. } => writeln!(
            w,
            r#"<rect x="{x}" y="{y}" width="{}" height="{}" rx="4" fill="none" stroke="{}" stroke-width="1.5"/>"#,
            number(rect.width),
            number(rect.height),
            style.highlight.hex()
        ),
        Role::LineRule => writeln!(
            w,
            r#"<line x1="{x}" y1="{y}" x2="{}" y2="{y}" stroke="{text}" stroke-width="1" stroke-opacity="0.25"/>"#,
            number(rect.right())
        ),
        Role::LaneLabel { text: label, .. } => writeln!(
            w,
            r#"<text x="{x}" y="{}" font-size="11" fill="{text}">{}</text>"#,
            number(rect.y + rect.height / 2.0 + 4.0),
            escape(label)
        ),
        Role::BeatNumber { beat } => writeln!(
            w,
            r#"<text x="{x}" y="{}" font-size="10" fill="{text}" fill-opacity="0.7">{beat}</text>"#,
            number(rect.bottom() - 4.0)
        ),
    }
}

/// How opaque the step is drawn, from the loudest to a rest.
const fn step_opacity(kind: Step) -> f32 {
    match kind {
        Step::Accent => 1.0,
        Step::Stroke => 0.7,
        Step::Ghost => 0.35,
        Step::Rest => 0.1,
    }
}

/// A number as short text: at most two decimals, none when whole.
fn number(value: f32) -> String {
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

/// A time in beats as `f64`, for drawing only.
// Cycles of at most a few thousand beats, whose numerators and denominators
// are far below the 2^53 an `f64` holds exactly.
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
        let pieces: Vec<(usize, bool, f32)> = (0..sheet.lines.len())
            .flat_map(|line| {
                sheet
                    .line_shapes(line)
                    .iter()
                    .filter_map(move |shape| match shape.role {
                        Role::Step {
                            continued,
                            kind: Step::Stroke,
                            ..
                        } => Some((line, continued, shape.rect.width)),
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
        assert_eq!((first.0, first.1), (0, false));
        assert_eq!((second.0, second.1), (1, true));
        assert!(first.2 > 0.0 && second.2 > 0.0);
        assert!(first.2 < second.2);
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
                assert!(
                    rings
                        .iter()
                        .all(|ring| ring.rect.x.to_bits() == rings[0].rect.x.to_bits())
                );
                checked += 1;
            }
        }
        // Every meeting of the overview was drawn, and was checked.
        let overview = Overview::new(&pattern(&showcase())?)?;
        assert_eq!(checked, overview.meetings.len());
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

    fn any_step() -> impl Strategy<Value = Step> {
        prop_oneof![
            Just(Step::Rest),
            Just(Step::Ghost),
            Just(Step::Stroke),
            Just(Step::Accent),
        ]
    }

    proptest! {
        #[test]
        fn any_pattern_fits_the_page_and_its_steps_never_overlap(
            specs in proptest::collection::vec(
                (proptest::collection::vec(any_step(), 1..=6), 0_usize..6),
                1..=3,
            ),
            width in 60.0_f32..1500.0,
        ) {
            let steps = [
                StepDuration::QUARTER,
                StepDuration::EIGHTH,
                StepDuration::EIGHTH_TRIPLET,
                StepDuration::SIXTEENTH,
                StepDuration::tuplet(5, 4)?,
                StepDuration::tuplet(3, 2)?,
            ];
            let mut tracks = Vec::new();
            for (cell, choice) in &specs {
                tracks.push(Track {
                    instrument: Instrument::Snare,
                    cell: Cell::new(cell.clone())?,
                    step: *steps.get(*choice).ok_or(TestCaseError::fail("choice"))?,
                });
            }
            let overview = Overview::new(&Pattern { tracks })?;
            let sheet = layout(&overview, &options(width, specs.len()));
            for shape in &sheet.shapes {
                prop_assert!(shape.rect.x >= 0.0 && shape.rect.y >= 0.0);
                prop_assert!(shape.rect.right() <= sheet.width + EPSILON);
                prop_assert!(shape.rect.bottom() <= sheet.height + EPSILON);
            }
            for line in 0..sheet.lines.len() {
                for lane in 0..specs.len() {
                    let steps = steps_of(&sheet, line, lane);
                    for (before, after) in steps.iter().zip(steps.iter().skip(1)) {
                        prop_assert!(before.0 + before.1 <= after.0 + EPSILON);
                    }
                }
            }
            // Every meeting of the overview is drawn, once, at the x of its strokes.
            let drawn = sheet.shapes.iter().filter(|s| matches!(s.role, Role::Meeting { .. })).count();
            prop_assert_eq!(drawn, overview.meetings.len());
        }
    }
}
