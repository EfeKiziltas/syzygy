//! A sheet as an SVG file.

use std::io::Write;

use syzygy_engine::Step;

use super::{MARGIN, Piece, Rect, Role, Shape, Sheet, look};
use crate::error::ExportError;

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
    /// Text and beat lines.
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
    let mut subtitle = escape(&style.subtitle);
    if let Some(legend) = sheet.hat_legend() {
        subtitle.push_str(" · ");
        subtitle.push_str(&escape(legend));
    }
    writeln!(w, "<desc>{subtitle}</desc>")?;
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
        subtitle
    )?;
    for shape in &sheet.shapes {
        write_shape(w, shape, style, &text)?;
    }
    writeln!(w, "</svg>")
}

/// Writes one shape, on whole units: at its full size a unit is a pixel, and a side
/// between two pixels is drawn paler and wider than one that is on a pixel. (The
/// window does this by itself, for the pixels of its screen.)
fn write_shape<W: Write>(
    w: &mut W,
    shape: &Shape,
    style: &SheetStyle,
    text: &str,
) -> std::io::Result<()> {
    let rect = shape.rect.on_whole_units();
    let x = number(rect.x);
    match &shape.role {
        Role::Step { lane, kind, piece } => write_step(w, rect, style, *lane, *kind, *piece),
        Role::BeatLine => write_line(w, rect, text, look::GRID_WIDTH, 0.18),
        Role::CycleEnd => write_line(w, rect, text, look::CYCLE_END_WIDTH, 0.9),
        Role::Meeting { .. } => {
            let strength = number(look::BAND_STRENGTH);
            let paint = format!(
                r#"fill="{}" fill-opacity="{strength}""#,
                style.highlight.hex()
            );
            write_rect(w, rect, look::BAND_RADIUS, &paint)
        }
        Role::MeetingRing {
            lane,
            conflict,
            looser_hat,
        } => {
            // The ring is inside of its rectangle, and SVG draws half of a stroke
            // on either side of an edge.
            let half = look::RING_WIDTH / 2.0;
            let paint = format!(
                r#"fill="none" stroke="{}" stroke-width="{}"{}"#,
                style.highlight.hex(),
                number(look::RING_WIDTH),
                dimmed_attribute(style, *lane, "stroke-opacity"),
            );
            write_rect(w, rect.grown(-half), look::RING_RADIUS - half, &paint)?;
            if *looser_hat {
                let slash = rect.slash();
                let edge = style.background.hex();
                let dim = dimmed_attribute(style, *lane, "opacity");
                for (width, colour) in [
                    (look::SLASH_OUTLINE, edge.as_str()),
                    (look::SLASH_WIDTH, text),
                ] {
                    writeln!(
                        w,
                        r#"<path d="M{} {}L{} {}" stroke="{colour}" stroke-width="{width}"{dim}/>"#,
                        number(slash.x),
                        number(slash.bottom()),
                        number(slash.right()),
                        number(slash.y),
                    )?;
                }
            }
            if !conflict {
                return Ok(());
            }
            let diamond = rect.diamond();
            let half = diamond.width / 2.0;
            let r = number(half);
            writeln!(
                w,
                r#"<path d="M{} {}l{r} -{r} {r} {r} -{r} {r}Z" fill="{text}" stroke="{}"{}/>"#,
                number(diamond.x),
                number(diamond.y + half),
                style.background.hex(),
                dimmed_attribute(style, *lane, "opacity"),
            )
        }
        Role::LineRule => write_line(w, rect, text, look::GRID_WIDTH, 0.25),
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

/// Writes a rectangle whose corners have this `radius`. `paint` is the attributes
/// that say how it is filled and outlined.
fn write_rect<W: Write>(w: &mut W, rect: Rect, radius: f32, paint: &str) -> std::io::Result<()> {
    writeln!(
        w,
        r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" {paint}/>"#,
        number(rect.x),
        number(rect.y),
        number(rect.width),
        number(rect.height),
        number(radius),
    )
}

/// Writes the line along `rect`, which has no width or no height. SVG draws half of
/// a stroke on either side, so a line that is an odd number of units wide goes along
/// the middle of a unit: then its sides are on whole ones.
fn write_line<W: Write>(
    w: &mut W,
    rect: Rect,
    colour: &str,
    stroke: f32,
    opacity: f32,
) -> std::io::Result<()> {
    let middle = (stroke / 2.0).fract();
    let (right, down) = if rect.width > 0.0 {
        (0.0, middle)
    } else {
        (middle, 0.0)
    };
    writeln!(
        w,
        r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{colour}" stroke-width="{}" stroke-opacity="{}"/>"#,
        number(rect.x + right),
        number(rect.y + down),
        number(rect.right() + right),
        number(rect.bottom() + down),
        number(stroke),
        number(opacity),
    )
}

/// Writes one piece of a step: a rounded box, a box that runs on to the next
/// line (square at the right), or a tail (a plain thin bar).
fn write_step<W: Write>(
    w: &mut W,
    rect: Rect,
    style: &SheetStyle,
    lane: usize,
    kind: Step,
    piece: Piece,
) -> std::io::Result<()> {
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
    let paint = format!(r#"fill="{}" fill-opacity="{opacity}""#, colour.hex());
    if piece == Piece::First {
        // Rounded at the left, square where it runs on to the next line.
        let round = look::STEP_RADIUS.min(rect.width / 2.0);
        let (x, y) = (number(rect.x), number(rect.y));
        let right = number(rect.right());
        let bottom = number(rect.bottom());
        writeln!(
            w,
            r#"<path d="M{} {y} H{right} V{bottom} H{} A{r} {r} 0 0 1 {x} {} V{} A{r} {r} 0 0 1 {} {y} Z" {paint}/>"#,
            number(rect.x + round),
            number(rect.x + round),
            number(rect.bottom() - round),
            number(rect.y + round),
            number(rect.x + round),
            r = number(round),
        )
    } else {
        write_rect(w, rect, radius, &paint)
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
pub(super) fn number(value: f32) -> String {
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
