//! Helpers that several of the tests use.

use proptest::prelude::*;
use std::error::Error;

use syzygy_engine::{Instrument, Overview, Pattern, Step, StepDuration, Track};

use super::{Colour, LayoutOptions, Sheet, SheetStyle, layout, write_overview_svg};

pub(super) type TestResult = Result<(), Box<dyn Error>>;

pub(super) fn pattern(tracks: &[(&str, StepDuration)]) -> Result<Pattern, Box<dyn Error>> {
    let mut built = Vec::new();
    for (text, step) in tracks {
        built.push(Track {
            part: Instrument::Kick.into(),
            cell: text.parse()?,
            step: *step,
        });
    }
    Ok(Pattern { tracks: built })
}

pub(super) fn options(width: f32, lanes: usize) -> LayoutOptions {
    LayoutOptions {
        width,
        label_width: 40.0,
        header_height: 0.0,
        labels: (0..lanes)
            .map(|lane| format!("Lane {}", lane + 1))
            .collect(),
    }
}

pub(super) fn sheet_of(
    tracks: &[(&str, StepDuration)],
    width: f32,
) -> Result<Sheet, Box<dyn Error>> {
    let overview = Overview::new(&pattern(tracks)?)?;
    Ok(layout(&overview, &options(width, tracks.len())))
}

pub(super) fn showcase() -> [(&'static str, StepDuration); 3] {
    [
        ("X...", StepDuration::SIXTEENTH),
        ("X..", StepDuration::SIXTEENTH),
        ("X.xx.", StepDuration::SIXTEENTH),
    ]
}

pub(super) fn style() -> SheetStyle {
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

pub(super) fn svg(sheet: &Sheet, style: &SheetStyle) -> Result<String, Box<dyn Error>> {
    let mut bytes = Vec::new();
    write_overview_svg(&mut bytes, sheet, style)?;
    Ok(String::from_utf8(bytes)?)
}

fn any_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        Just(Step::Rest),
        Just(Step::Ghost),
        Just(Step::Stroke),
        Just(Step::Accent),
    ]
}

pub(super) fn cell(length: impl Strategy<Value = usize>) -> impl Strategy<Value = Vec<Step>> {
    length.prop_flat_map(|length| proptest::collection::vec(any_step(), length..=length))
}

/// A snare in "3 over 4" (21 strokes, a step of 4/3 beat) against a kick in
/// quarters: 28 beats, 7 meetings, and steps that cross the end of a line.
pub(super) fn three_over_four() -> Result<[(&'static str, StepDuration); 2], Box<dyn Error>> {
    Ok([
        ("Xxx", StepDuration::tuplet(3, 4)?),
        ("Xxxxxxx", StepDuration::QUARTER),
    ])
}
