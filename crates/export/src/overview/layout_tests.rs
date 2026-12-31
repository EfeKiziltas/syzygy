//! Tests of where everything goes on the page.

use proptest::prelude::*;
use std::error::Error;
use std::io::Write;

use syzygy_engine::{Beats, Cell, Instrument, Overview, Pattern, Step, StepDuration, Track};

use super::svg::number;
use super::test_support::{
    TestResult, cell, options, pattern, sheet_of, showcase, style, svg, three_over_four,
};
use super::{
    BAND_PAD, HEADER_HEIGHT, LANE_GAP, LANE_HEIGHT, LINE_GAP, LayoutOptions, MARGIN,
    MAX_PAGE_WIDTH, MIN_BEAT_WIDTH, MIN_STEP_WIDTH, Piece, RING_PAD, RULER_HEIGHT, Rect, Role,
    STEP_GAP, Shape, Sheet, ceil_beats, layout, look, narrow, ratio_to_f64, to_f32, to_f32_ratio,
    to_f64, to_u64, write_overview_svg,
};

const EPSILON: f32 = 1e-3;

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
    assert!((ends.first().copied().ok_or("no end")? - (sheet.left + 3.0 * 40.0)).abs() < EPSILON);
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
    let all = syzygy_engine::all_variants!(Piece: Whole, First, Middle, Last);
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
                    matches!(other.role, Role::MeetingRing { lane, .. } if lanes.contains(&lane))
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

#[test]
fn simultaneous_conflict_marks_line_up_even_when_the_notes_end_apart() -> TestResult {
    let mut hands = pattern(&[
        ("XX", StepDuration::QUARTER),
        ("X.", StepDuration::EIGHTH),
        ("X...", StepDuration::SIXTEENTH),
    ])?;
    for (track, drum) in
        hands
            .tracks
            .iter_mut()
            .zip([Instrument::Ride, Instrument::Snare, Instrument::Tom])
    {
        track.part = drum.into();
    }
    let overview = Overview::new(&hands)?;
    assert_eq!(overview.conflicts().len(), 2);
    for (width, lines) in [(1_000.0, 1), (132.0, 2)] {
        let sheet = layout(&overview, &options(width, 3));
        assert_eq!(sheet.lines().len(), lines);
        let mut count = 0;
        for shape in sheet.shapes() {
            if let Role::MeetingRing { conflict: true, .. } = shape.role {
                let mark = shape.rect.diamond();
                assert_eq!(mark.x.to_bits(), shape.rect.x.to_bits());
                assert!(mark.right() <= shape.rect.right());
                count += 1;
            }
        }
        assert_eq!(count, 6);
    }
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
            Role::MeetingRing { lane, .. } => Some((lane, shape.rect)),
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
    let position = |wanted: fn(&Role) -> bool| sheet.shapes.iter().position(|s| wanted(&s.role));
    let band = position(|role| matches!(role, Role::Meeting { .. })).ok_or("no band")?;
    let step = position(|role| matches!(role, Role::Step { .. })).ok_or("no step")?;
    let ring = position(|role| matches!(role, Role::MeetingRing { .. })).ok_or("no ring")?;
    assert!(band < step && step < ring);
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
    assert!((sheet.lines.first().ok_or("no line")?.top - (MARGIN + HEADER_HEIGHT)).abs() < EPSILON);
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
    assert_eq!((sheet.beats_per_line, sheet.cycle()), (2, 4.0));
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
fn the_line_returns_to_the_start_on_a_fractional_repeat() -> TestResult {
    let sheet = sheet_of(&[("X...", StepDuration::tuplet(5, 1)?)], 1000.0)?;
    let x = |beat| sheet.playhead(beat).map(|p| p.x).ok_or("no playhead");
    // Three 4/5-beat cycles. Taking 2.4 modulo 0.8 puts us at the far end.
    let edge = 12.0_f64 / 5.0;
    let sample = 1.0 / 24_000.0;
    assert!(x(edge - sample)? > sheet.left + 0.79 * sheet.beat_width);
    assert!(x(edge.next_down())? > sheet.left + 0.79 * sheet.beat_width);
    assert!((x(edge)? - sheet.left).abs() < EPSILON);
    assert!(x(edge + sample)? > sheet.left);
    assert!(x(edge + sample)? < sheet.left + 0.001 * sheet.beat_width);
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
        cycle: Beats::from_integer(0),
        lines: Vec::new(),
        shapes: Vec::new(),
        has_hat_slash: false,
    };
    assert_eq!(sheet.playhead(1.0), None);
    sheet.cycle = Beats::from_integer(2);
    assert_eq!(sheet.playhead(1.0), None);
    assert_eq!(sheet.line_shapes(0), []);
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
            part: Instrument::Kick.into(),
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
    let mut with_long_steps: Vec<(usize, StepDuration)> = (0..4).map(|_| (32, sixteenth)).collect();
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
    assert_eq!(look::RING_WIDTH, 1.5);
    assert_eq!(look::CYCLE_END_WIDTH, 2.0);
    assert_eq!(look::BAND_STRENGTH, 0.3);
    assert_eq!(look::LANE_LABEL_SIZE, 11.0);
    assert_eq!(look::BEAT_NUMBER_SIZE, 10.0);
    assert_eq!(look::TAIL_HEIGHT_SHARE, 1.0 / 3.0);
    assert_eq!(look::TAIL_STRENGTH, 0.6);
    assert_eq!(look::INAUDIBLE_STRENGTH, 0.5);
    assert_eq!(Step::ALL.map(look::step_opacity), [0.1, 0.35, 0.7, 1.0]);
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
        let right = sheet.left() + to_f32_ratio(Beats::from_integer(beats)) * sheet.beat_width();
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

/// (cell, strokes, beats) of one track.
type Spec = (Vec<Step>, u64, u64);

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
            let last =
                ceil_beats(step.start + step.duration).saturating_sub(1) / sheet.beats_per_line();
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
                matches!(shape.role, Role::MeetingRing {lane:of, ..} if of == lane)
                    && (shape.rect.x + RING_PAD - x).abs() < EPSILON
            });
            prop_assert!(ring.is_some(), "no ring for lane {lane} at {x}");
        }
    }
    // A ring is round a box that is an attack, never a tail.
    for shape in sheet.shapes() {
        if let Role::MeetingRing { lane, .. } = shape.role {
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
    prop_assert!((end.rect.x - (sheet.left() + narrow(into) * sheet.beat_width())).abs() < EPSILON);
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
                part: Instrument::Snare.into(),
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
    assert!((sheet.left() + 14.0 * sheet.beat_width() - (sheet.width() - MARGIN)).abs() < EPSILON);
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
        // The piece before a tail reaches the edge of its line with no gap, and has no ring or band.
        let line_end =
            sheet.left() + to_f32(usize::try_from(sheet.beats_per_line())?) * sheet.beat_width();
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
                    .filter(|attribute| {
                        !matches!(
                            attribute.name(),
                            "opacity" | "stroke-opacity" | "fill-opacity"
                        )
                    })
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

#[test]
fn a_slash_marks_only_a_looser_hat_written_at_the_same_instant() -> TestResult {
    use syzygy_engine::Articulation::{
        HatBowOpen, HatEdgeClosed, HatEdgeHalfOpen, HatPedal, HatSplash,
    };

    for (a, b, marked) in [
        (HatBowOpen, HatPedal, Some(0)),
        (HatEdgeClosed, HatBowOpen, Some(1)),
        (HatSplash, HatEdgeHalfOpen, Some(1)),
        (HatBowOpen, HatEdgeHalfOpen, Some(0)),
        (HatEdgeClosed, HatPedal, None),
        (HatBowOpen, HatBowOpen, None),
    ] {
        let mut hats = pattern(&[
            ("XX", StepDuration::QUARTER),
            ("X..X", StepDuration::EIGHTH),
            ("XX", StepDuration::QUARTER),
        ])?;
        // A MIDI key on its own is not a hi-hat technique.
        let other = syzygy_engine::Part::new("Tambourine", HatPedal.info().key);
        for (track, part) in hats.tracks.iter_mut().zip([a.into(), b.into(), other]) {
            track.part = part;
        }
        let score = Overview::new(&hats)?;
        for width in [132.0, 1000.0] {
            let sheet = layout(&score, &options(width, 3));
            let slashes: Vec<_> = sheet
                .shapes()
                .iter()
                .filter_map(|shape| {
                    let Role::MeetingRing {
                        lane,
                        looser_hat: true,
                        ..
                    } = shape.role
                    else {
                        return None;
                    };
                    let slash = shape.rect.slash();
                    assert!(slash.y > shape.rect.diamond().bottom());
                    assert!(slash.right() <= shape.rect.right());
                    Some(lane)
                })
                .collect();
            assert_eq!(
                slashes,
                marked.into_iter().collect::<Vec<_>>(),
                "{a:?} and {b:?}"
            );
            assert_eq!(sheet.hat_legend().is_some(), marked.is_some());
        }
    }
    Ok(())
}
